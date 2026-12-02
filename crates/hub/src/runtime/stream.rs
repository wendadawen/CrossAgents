use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossagents_core::{
    Agent, AgentId, AgentKey, AgentStatus, DiffSource, DriverSession, EventBus, EventKind,
    MessageId, MessageSource, OutputStream, Prompt, QueuedReason, SessionEvent, SessionEventKind,
    StopReason, Store,
};
use tokio::sync::mpsc;

use crate::runtime::stream_rules::{Injection, StreamRules};

use super::inbox::Inbox;
use super::notices::NoticeState;
use super::{Control, LiveMap, announce_inbox, publish, set_status};

const FLUSH_INTERVAL: Duration = Duration::from_millis(32);
const IMMEDIATE_FLUSH_BYTES: usize = 256;

/// Live output of one tool call kept in the event log; the rest is dropped (the call's
/// detail still carries the tail of it).
const TOOL_OUTPUT_LIMIT: usize = 64 * 1024;
/// Output kept in a tool call's detail.
const DETAIL_OUTPUT_LIMIT: usize = 32 * 1024;

/// Runs one prompt at a time from the inbox. With `diff_dir` (drivers without
/// `structured_diff`), snapshots that directory around each turn to tell what it changed.
pub(super) async fn run_turns(
    session: Arc<dyn DriverSession>,
    inbox: Arc<Inbox>,
    control: mpsc::UnboundedSender<Control>,
    diff_dir: Option<PathBuf>,
    adopted: Option<MessageId>,
    notices: Arc<NoticeState>,
    store: Arc<dyn Store>,
) {
    // The turn a previous hub started goes on in the process taken over; it ends first.
    if let Some(message_id) = adopted {
        let result = match session.adopted_turn().await {
            Some(result) => result
                .map(|outcome| outcome.stop_reason)
                .map_err(|e| e.to_string()),
            None => Ok(StopReason::Interrupted),
        };
        let ended = matches!(&result, Ok(StopReason::EndTurn));
        notices.settle(store.as_ref(), message_id, ended).await;
        inbox.finish_turn();
        if !report_turn(&control, message_id, result, None).await {
            return;
        }
    }
    while let Some((message_id, prompt)) = next_turn(&inbox, &notices).await {
        // Before the turn is announced: an interrupt that follows the announcement must find
        // the prompt already running.
        let base = match &diff_dir {
            Some(dir) => crate::workspace::snapshot::take(dir).await,
            None => None,
        };
        let _ = control.send(Control::TurnStarted(message_id));
        let result = session
            .prompt_with(&prompt)
            .await
            .map(|outcome| outcome.stop_reason)
            .map_err(|e| e.to_string());
        let diff = match (&diff_dir, base) {
            (Some(dir), Some(base)) => match crate::workspace::snapshot::take(dir).await {
                Some(head) => crate::workspace::snapshot::diff(dir, &base, &head).await,
                None => None,
            },
            _ => None,
        };
        // Deleted only when the turn ends on its own. A failure or interrupt keeps the
        // rows and counts one failed automatic wake.
        let ended = matches!(&result, Ok(StopReason::EndTurn));
        notices.settle(store.as_ref(), message_id, ended).await;
        inbox.finish_turn();
        if !report_turn(&control, message_id, result, diff).await {
            return;
        }
    }
}

/// Hands a finished turn to the forwarder and waits until it has published it; `false`
/// when the forwarder is gone (so is the session).
///
/// The next prompt must not reach the session before this: the forwarder would still be
/// reading the last turn's output, and the transcript would file it under the new turn.
async fn report_turn(
    control: &mpsc::UnboundedSender<Control>,
    message_id: MessageId,
    result: Result<StopReason, String>,
    diff: Option<String>,
) -> bool {
    let (done, published) = tokio::sync::oneshot::channel();
    if control
        .send(Control::TurnFinished(message_id, result, diff, done))
        .is_err()
    {
        return false;
    }
    published.await.is_ok()
}

/// The next inbox message, marking its notice versions in flight in the same critical
/// section as the pop so a flush cannot queue them a second time.
async fn next_turn(inbox: &Inbox, notices: &NoticeState) -> Option<(MessageId, Prompt)> {
    loop {
        enum Step {
            Closed,
            Wait,
            Ready((MessageId, Prompt)),
        }
        let step = {
            let _turn = notices.turn.lock().unwrap();
            if let Some(message) = inbox.pop_turn() {
                notices.mark_inflight(message.0);
                Step::Ready(message)
            } else if inbox.is_closed() {
                Step::Closed
            } else {
                Step::Wait
            }
        };
        match step {
            Step::Closed => return None,
            Step::Ready(message) => return Some(message),
            Step::Wait => inbox.wait_for_message().await,
        }
    }
}

/// Error phrases that specifically indicate a model is unavailable, not a temporary failure.
pub(super) fn unavailable_model_error(error: &str) -> bool {
    const PHRASES: &[&str] = &[
        "service info not found",
        "model not found",
        "model does not exist",
        "model is not available",
        "model is unavailable",
        "invalid model",
        "unknown model",
        "unsupported model",
    ];
    let lower = error.to_ascii_lowercase();
    if lower
        .split(|c: char| !c.is_ascii_digit())
        .any(|n| n == "429")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        // An incompatible `--effort` flag (e.g. `agy`: `--model X conflicts with --effort=Y`)
        // is a bad flag combination, not an unavailable model.
        || lower.contains("conflicts with --effort")
        || lower.contains("--effort is not supported")
        || lower.contains("invalid --effort")
        || (lower.contains(" has no ") && lower.contains(" effort"))
    {
        return false;
    }
    PHRASES.iter().any(|phrase| lower.contains(phrase))
}

pub(super) async fn learn_model_result(
    bus: &EventBus,
    agent: Option<&Agent>,
    reason: StopReason,
    error: Option<&str>,
) {
    let Some(agent) = agent else {
        return;
    };
    let Some(model) = agent.model.as_deref().filter(|m| !m.is_empty()) else {
        return;
    };
    let account = agent
        .config
        .get("account")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let result = if reason == StopReason::EndTurn {
        bus.store()
            .clear_unavailable_model(&agent.plugin, account, model)
            .await
    } else if reason == StopReason::Error && error.is_some_and(unavailable_model_error) {
        bus.store()
            .record_unavailable_model(&agent.plugin, account, model, error.unwrap())
            .await
    } else {
        return;
    };
    if let Err(err) = result {
        tracing::warn!(error = %err, "cannot update model availability");
    }
}

/// Files a context window the CLI reported under the agent's plugin and account, by the
/// CLI's own model id and, when it differs, by the model name the agent launches with.
async fn remember_context_window(
    bus: &EventBus,
    id: AgentId,
    account: Option<&str>,
    model: &str,
    size: u64,
) {
    if size == 0 {
        return;
    }
    let Ok(agent) = bus.store().get_agent(&AgentKey::Id(id)).await else {
        return;
    };
    let account = account.unwrap_or("");
    let mut names = vec![model];
    if let Some(launch) = agent
        .model
        .as_deref()
        .filter(|m| !m.is_empty() && *m != model)
    {
        names.push(launch);
    }
    for name in names {
        if let Err(err) = bus
            .store()
            .record_context_window(&agent.plugin, account, name, size)
            .await
        {
            tracing::warn!(error = %err, "cannot record context window");
        }
    }
}

/// Turns session events and turn control into published events, coalescing output text.
#[allow(clippy::too_many_arguments)]
pub(super) async fn forward_events(
    bus: Arc<EventBus>,
    id: AgentId,
    mut events: mpsc::UnboundedReceiver<SessionEvent>,
    mut control: mpsc::UnboundedReceiver<Control>,
    live: LiveMap,
    generation: u64,
    mut rules: StreamRules,
    mut witness: Option<crate::plugins::cli_runs::Witness>,
    account: Option<String>,
    adopted: Option<MessageId>,
) {
    let mut out = Coalescer::default();
    let mut tick = tokio::time::interval(FLUSH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut events_open = true;
    let mut running = adopted;
    let mut turn_agent = bus.store().get_agent(&AgentKey::Id(id)).await.ok();
    let mut turn_error: Option<String> = None;
    loop {
        tokio::select! {
            // Not while a control waits: the prompt of a turn being announced may already
            // be out, and its output must be read after the announcement, not before.
            event = events.recv(), if events_open && control.is_empty() => match event {
                Some(event) => {
                    if let SessionEventKind::ContextWindow { model, size } = &event.kind {
                        remember_context_window(&bus, id, account.as_deref(), model, *size).await;
                        continue;
                    }
                    if let Some(witness) = witness.as_mut() { witness.observe(&event); }
                    if let SessionEventKind::Error { message } | SessionEventKind::Exited { message, .. } = &event.kind && unavailable_model_error(message) { turn_error = Some(message.clone()); }
                    let reason = if matches!(&event.kind, SessionEventKind::Exited { cause: Some(crossagents_core::ExitCause::Killed), .. }) { StopReason::Cancelled } else { StopReason::Error };
                    if handle_session_event(&bus, id, event, &mut out, &live, generation, &mut rules).await {
                        if let Some(message_id) = running.take() {
                            learn_model_result(&bus, turn_agent.as_ref(), reason, turn_error.as_deref()).await;
                            publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: reason }).await;
                        }
                        return;
                    }
                }
                None => events_open = false,
            },
            ctl = control.recv() => {
                // Everything the session emitted before this point is already queued (except on TurnStarted).
                if !matches!(ctl, Some(Control::TurnStarted(..))) {
                    while let Ok(event) = events.try_recv() {
                        if let SessionEventKind::ContextWindow { model, size } = &event.kind {
                            remember_context_window(&bus, id, account.as_deref(), model, *size).await;
                            continue;
                        }
                        if let Some(witness) = witness.as_mut() { witness.observe(&event); }
                        if let SessionEventKind::Error { message } | SessionEventKind::Exited { message, .. } = &event.kind && unavailable_model_error(message) { turn_error = Some(message.clone()); }
                        let reason = if matches!(&event.kind, SessionEventKind::Exited { cause: Some(crossagents_core::ExitCause::Killed), .. }) { StopReason::Cancelled } else { StopReason::Error };
                        if handle_session_event(&bus, id, event, &mut out, &live, generation, &mut rules).await {
                            if let Some(message_id) = running.take() {
                                learn_model_result(&bus, turn_agent.as_ref(), reason, turn_error.as_deref()).await;
                                publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: reason }).await;
                            }
                            return;
                        }
                    }
                }
                out.flush(&bus, id).await;
                match ctl {
                    Some(Control::TurnStarted(message_id)) => {
                        running = Some(message_id);
                        turn_agent = bus.store().get_agent(&AgentKey::Id(id)).await.ok();
                        rules.turn_started();
                        set_status(&bus, id, AgentStatus::Running).await;
                        publish(&bus, EventKind::AgentTurnStarted { id, message_id }).await;
                        announce_inbox(&bus, id, &live, generation).await;
                    }
                    Some(Control::Compacted) => rules.compacted(),
                    Some(Control::TurnFinished(message_id, result, diff, done)) => {
                        if running == Some(message_id) {
                            running = None;
                        }
                        rules.turn_finished();
                        let stop_reason = match result {
                            Ok(reason) => reason,
                            Err(message) => {
                                if unavailable_model_error(&message) { turn_error = Some(message.clone()); }
                                publish(&bus, EventKind::AgentError { id, message }).await;
                                StopReason::Error
                            }
                        };
                        learn_model_result(&bus, turn_agent.as_ref(), stop_reason, turn_error.as_deref()).await;
                        turn_error = None;
                        // Read-only turns have nothing to show.
                        if let Some(diff) = diff.filter(|d| !d.is_empty()) {
                            publish(
                                &bus,
                                EventKind::AgentTurnDiff {
                                    id,
                                    diff,
                                    message_id: Some(message_id),
                                    source: Some(DiffSource::Hub),
                                },
                            )
                            .await;
                        }
                        publish(
                            &bus,
                            EventKind::AgentTurnCompleted {
                                id,
                                message_id,
                                stop_reason,
                            },
                        )
                        .await;
                        // Only a session that is still ours and has nothing queued is idle;
                        // a stopped one keeps its status.
                        let idle = live
                            .lock()
                            .await
                            .get(&id)
                            .filter(|l| l.generation == generation)
                            .map(|l| l.inbox.is_idle());
                        if idle == Some(true) {
                            set_status(&bus, id, AgentStatus::Idle).await;
                        }
                        announce_inbox(&bus, id, &live, generation).await;
                        // The next turn may start now (see `Control`).
                        let _ = done.send(());
                    }
                    Some(Control::Stopped) | None => {
                        if let Some(message_id) = running.take() {
                            publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: StopReason::Cancelled }).await;
                        }
                        return;
                    }
                    Some(Control::Detached) => return,
                }
            },
            _ = tick.tick() => out.flush(&bus, id).await,
        }
    }
}

/// Returns `true` when the session is gone and forwarding should end.
async fn handle_session_event(
    bus: &Arc<EventBus>,
    id: AgentId,
    event: SessionEvent,
    out: &mut Coalescer,
    live: &LiveMap,
    generation: u64,
    rules: &mut StreamRules,
) -> bool {
    let SessionEvent { kind: event, .. } = event;
    match event {
        SessionEventKind::Output { stream, text } => {
            let injections = rules.on_output(&text);
            out.push(bus, id, Stream::Output(stream), text).await;
            if !injections.is_empty() {
                // The output that matched goes out before the rule that answers it.
                out.flush(bus, id).await;
                // Handing the rule in may wait on the driver (a steer is a request, and an
                // interrupt is not always instant), so it runs beside the pump: output keeps
                // flowing while it does.
                tokio::spawn(inject(
                    bus.clone(),
                    id,
                    live.clone(),
                    generation,
                    injections,
                ));
            }
            return false;
        }
        SessionEventKind::ToolOutput { tool_call_id, text } => {
            out.push(bus, id, Stream::Tool(tool_call_id), text).await;
            return false;
        }
        _ => {}
    }
    out.flush(bus, id).await;
    // What a tool call says, for the stream rules: its name and kind, then its arguments.
    let tool_text = match &event {
        SessionEventKind::ToolCall { title, kind, .. } => {
            Some(format!("{} {title}", kind.as_deref().unwrap_or_default()))
        }
        SessionEventKind::ToolDetail { detail, .. } => Some(format!(
            "{} {}",
            detail.command.as_deref().unwrap_or_default(),
            detail.arguments.as_deref().unwrap_or_default()
        )),
        _ => None,
    };
    let kind = match event {
        SessionEventKind::Output { .. } | SessionEventKind::ToolOutput { .. } => unreachable!(),
        SessionEventKind::Started { session_id } => {
            EventKind::AgentSessionStarted { id, session_id }
        }
        SessionEventKind::ToolCall {
            tool_call_id,
            title,
            kind,
            status,
        } => EventKind::AgentToolCall {
            id,
            tool_call_id,
            title,
            kind,
            status,
        },
        SessionEventKind::ToolCallUpdated {
            tool_call_id,
            title,
            status,
        } => EventKind::AgentToolCallUpdated {
            id,
            tool_call_id,
            title,
            status,
        },
        SessionEventKind::ToolDetail {
            tool_call_id,
            mut detail,
        } => {
            detail.output = detail.output.map(|o| tail(o, DETAIL_OUTPUT_LIMIT));
            EventKind::AgentToolDetail {
                id,
                tool_call_id,
                detail,
            }
        }
        SessionEventKind::Usage {
            used,
            size,
            cost_usd,
            tokens,
        } => EventKind::AgentUsage {
            id,
            used,
            size,
            cost_usd,
            tokens,
        },
        // Kept by `forward_events`; not for the interface.
        SessionEventKind::ContextWindow { .. } => return false,
        SessionEventKind::TurnDiff { diff, .. } => EventKind::AgentTurnDiff {
            id,
            diff,
            message_id: None,
            source: None,
        },
        SessionEventKind::RateLimits { limits } => EventKind::AgentRateLimits { id, limits },
        SessionEventKind::ContextBreakdown { parts } => EventKind::AgentContext { id, parts },
        SessionEventKind::PermissionRequested { request, decision } => EventKind::AgentPermission {
            id,
            kind: request.kind,
            title: request.title,
            decision,
        },
        SessionEventKind::Warning { message } => EventKind::AgentWarning { id, message },
        SessionEventKind::Error { message } => EventKind::AgentError { id, message },
        SessionEventKind::SteerRead { message_id } => EventKind::AgentSteerRead { id, message_id },
        SessionEventKind::PromptViaFile => EventKind::AgentPromptViaFile { id },
        // The agent compacted its own context; rules may be re-sent and the timeline records it.
        SessionEventKind::Compacted => {
            rules.compacted();
            EventKind::AgentCompacted { id }
        }
        // Turn boundaries come from control messages.
        SessionEventKind::TurnStarted { .. } | SessionEventKind::TurnCompleted { .. } => {
            return false;
        }
        SessionEventKind::Exited {
            message,
            cause,
            code,
        } => {
            // The process died on its own: forget the session if it is still ours, and take
            // back what was waiting for it (it would never run).
            let mut map = live.lock().await;
            let gone = match map.get(&id) {
                Some(l) if l.generation == generation => map.remove(&id),
                _ => None,
            };
            drop(map);
            if let Some(gone) = gone {
                let waiting: Vec<MessageId> = gone
                    .inbox
                    .waiting
                    .lock()
                    .unwrap()
                    .drain(..)
                    .map(|(m, _)| m)
                    .collect();
                for message_id in waiting {
                    // A person's message carries notices without being the digest. The
                    // process is gone, so the turn will not finish and release them.
                    if let Err(err) = bus.store().settle_carried_notices(message_id, false).await {
                        tracing::warn!(%message_id, error = %err, "cannot release notices a waiting message carried");
                    }
                    publish(bus, EventKind::AgentInputWithdrawn { id, message_id }).await;
                }
            }
            publish(
                bus,
                EventKind::AgentExited {
                    id,
                    cause,
                    code,
                    message: message.clone(),
                },
            )
            .await;
            publish(bus, EventKind::AgentError { id, message }).await;
            set_status(bus, id, AgentStatus::Error).await;
            return true;
        }
    };
    publish(bus, kind).await;
    if let Some(text) = tool_text {
        let injections = rules.on_tool(&text);
        if !injections.is_empty() {
            tokio::spawn(inject(
                bus.clone(),
                id,
                live.clone(),
                generation,
                injections,
            ));
        }
    }
    false
}

/// Sends stream rules into the session's running turn: steered when the driver can take
/// them in; otherwise the turn is interrupted and the rules run next, ahead of what waits.
/// Only the session that matched is served; a session already replaced gets nothing.
///
/// Runs as its own task: the driver's steer and interrupt are calls that can take seconds
/// (an ACP interrupt may wait on the agent's process), and the event pump must not wait for
/// them.
async fn inject(
    bus: Arc<EventBus>,
    id: AgentId,
    live: LiveMap,
    generation: u64,
    injections: Vec<Injection>,
) {
    if injections.is_empty() {
        return;
    }
    let Some(live) = live
        .lock()
        .await
        .get(&id)
        .filter(|l| l.generation == generation)
        .cloned()
    else {
        return;
    };
    if live.inbox.is_closed() {
        return;
    }
    let mut queued = Vec::new();
    for injection in injections {
        let message_id = MessageId::new();
        if live.steer && live.inbox.is_running() {
            let prompt = Prompt {
                text: injection.text.clone(),
                attachments: Vec::new(),
            };
            if live.session.steer(message_id, &prompt).await.is_ok() {
                tracing::debug!(rule = %injection.rule, "stream rule steered into the turn");
                publish(
                    &bus,
                    EventKind::AgentSteered {
                        id,
                        message_id,
                        text: injection.text,
                        // A stream rule is the hub's own text; it is counted as a notice.
                        from: Some(MessageSource::Notice),
                        attachments: Vec::new(),
                    },
                )
                .await;
                continue;
            }
        }
        queued.push(injection);
    }
    if queued.is_empty() {
        return;
    }
    // The driver cannot take them into the turn: interrupt it, and run the rules next.
    let text = queued
        .iter()
        .map(|injection| injection.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let message_id = MessageId::new();
    if live.inbox.is_running() {
        let _ = live.session.interrupt().await;
    }
    live.inbox.push(
        (
            message_id,
            Prompt {
                text: text.clone(),
                attachments: Vec::new(),
            },
        ),
        true,
    );
    tracing::debug!(
        rules = queued.len(),
        "stream rules interrupt the turn and run next"
    );
    publish(
        &bus,
        EventKind::AgentInput {
            id,
            message_id,
            text,
            queued: true,
            from: Some(MessageSource::Notice),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: Some(QueuedReason::TurnRunning),
        },
    )
    .await;
    // What waits changed: say the new state with it.
    publish(
        &bus,
        EventKind::AgentDeliveryChanged {
            id,
            delivery: live.inbox.delivery(),
        },
    )
    .await;
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stream {
    Output(OutputStream),
    Tool(String),
}

/// Joins streamed text into fewer events while flushing leading tokens promptly.
#[derive(Default)]
struct Coalescer {
    buffer: Option<(Stream, String)>,
    last_flush: Option<tokio::time::Instant>,
    /// Bytes of live output published per tool call.
    tool_bytes: HashMap<String, usize>,
}

impl Coalescer {
    async fn push(&mut self, bus: &EventBus, id: AgentId, stream: Stream, text: String) {
        let is_output = matches!(stream, Stream::Output(_));
        let text = match &stream {
            Stream::Tool(call) => {
                let used = self.tool_bytes.entry(call.clone()).or_default();
                let room = TOOL_OUTPUT_LIMIT.saturating_sub(*used);
                if room == 0 { return; }
                let text = head(text, room);
                *used += text.len();
                text
            }
            Stream::Output(_) => text,
        };
        match &mut self.buffer {
            Some((current, buf)) if *current == stream => buf.push_str(&text),
            _ => {
                self.flush(bus, id).await;
                self.buffer = Some((stream, text));
            }
        }
        let should_flush = is_output
            && self.buffer.as_ref().is_some_and(|(_, b)| {
                b.len() >= IMMEDIATE_FLUSH_BYTES
                    || self.last_flush.is_none_or(|t| t.elapsed() >= FLUSH_INTERVAL)
            });
        if should_flush { self.flush(bus, id).await; }
    }
    async fn flush(&mut self, bus: &EventBus, id: AgentId) {
        let Some((stream, text)) = self.buffer.take() else { return; };
        if text.is_empty() { return; }
        self.last_flush = Some(tokio::time::Instant::now());
        let kind = match stream {
            Stream::Output(stream) => EventKind::AgentOutput { id, stream, text },
            Stream::Tool(tool_call_id) => EventKind::AgentToolOutput { id, tool_call_id, text },
        };
        publish(bus, kind).await;
    }
}

/// At most `limit` bytes from the start of `text`, cut at a character boundary.
fn head(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// At most `limit` bytes from the end of `text`, marked when something was cut.
fn tail(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!(
        "…（前面省略 {start} 字节）
{}",
        &text[start..]
    )
}
