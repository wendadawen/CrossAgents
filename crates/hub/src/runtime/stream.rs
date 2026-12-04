use std::path::PathBuf;
use std::sync::{Arc, Weak};

use crossagents_core::{
    Agent, AgentId, AgentStatus, DiffSource, EventBus, EventKind, MessageId, Prompt, SessionEvent,
    SessionEventKind, StopReason, Store,
};
use tokio::sync::mpsc;

use crate::runtime::stream_rules::StreamRules;

use super::inbox::Inbox;
use super::notices::NoticeState;
use super::stream_coalesce::{Coalescer, FLUSH_INTERVAL, Stream};
use super::stream_inject::inject;
use super::tool_evidence::ToolEvidence;
use super::{
    Control, LiveMap, Runtime, RuntimeInner, TurnSession, announce_inbox, publish, set_status,
};
use crossagents_core::driver::{DriverToolEvent, WorkerSessionPermission};
use crossagents_core::tool_lifecycle::UnknownEvidence;

/// Runs one prompt at a time from the inbox. With `diff_dir` (drivers without
/// `structured_diff`), snapshots that directory around each turn to tell what it changed.
pub(super) async fn run_turns(
    live: TurnSession,
    inbox: Arc<Inbox>,
    control: mpsc::UnboundedSender<Control>,
    diff_dir: Option<PathBuf>,
    adopted: Option<MessageId>,
    notices: Arc<NoticeState>,
    store: Arc<dyn Store>,
) {
    let TurnSession { runtime, id, generation, worker_permission, session } = live;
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
        // A delayed steer acknowledgement still belongs to this execution. Keep the
        // turn open until its attempt has settled and its receipt is persisted.
        let _steering = inbox.steering.lock().await;
        let _admission = inbox.admit.lock().await;
        if !report_turn(&control, message_id, result, None).await {
            return;
        }
    }
    while let Some((message_id, prompt)) = next_turn(&runtime, id, generation, worker_permission, &inbox, &notices).await {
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
        // A delayed steer acknowledgement still belongs to this execution. Keep the
        // turn open until its attempt has settled and its receipt is persisted.
        let _steering = inbox.steering.lock().await;
        let _admission = inbox.admit.lock().await;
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
async fn next_turn(
    runtime: &Weak<RuntimeInner>,
    id: AgentId,
    generation: u64,
    worker_permission: Option<WorkerSessionPermission>,
    inbox: &Inbox,
    notices: &NoticeState,
) -> Option<(MessageId, Prompt)> {
    loop {
        let handle = Runtime {
            inner: runtime.upgrade()?,
        };
        match handle
            .refresh_team_permission(id, generation, worker_permission)
            .await
        {
            Ok(true) => return None,
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(agent = %id, error = %err, "cannot verify worker permission before turn");
                let _ = handle.stop(id).await;
                return None;
            }
        }
        enum Step {
            Closed,
            Wait,
            Withdrawn,
            Ready((MessageId, Prompt)),
        }
        let step = {
            // A driver steer may take time. Acquire its per-session barrier before the
            // global notice gate, then take admission in the same order as notice senders.
            let _steering = inbox.steering.lock().await;
            let _gate = notices.gate.lock().await;
            let _admission = inbox.admit.lock().await;
            if let Some((message, mut prompt)) = inbox.pop_turn() {
                // Claim and explicit waiting are ordered by the same gate. No invalid
                // continuation text leaves this boundary, even when cleanup failed.
                if handle.prepare_notice_prompt(id, message, &mut prompt).await {
                    Step::Ready((message, prompt))
                } else {
                    inbox.finish_turn();
                    handle.withdraw_obsolete_prompt(id, message).await;
                    Step::Withdrawn
                }
            } else if inbox.is_closed() {
                Step::Closed
            } else {
                Step::Wait
            }
        };
        drop(handle);
        match step {
            Step::Closed => return None,
            Step::Ready(message) => return Some(message),
            Step::Wait => inbox.wait_for_message().await,
            Step::Withdrawn => continue,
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
    } else if reason == StopReason::Error
        && let Some(err) = error
        && unavailable_model_error(err)
    {
        bus.store()
            .record_unavailable_model(&agent.plugin, account, model, err)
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
    let Ok(agent) = bus.store().get_agent(id).await else {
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

pub(super) struct ForwardEvents {
    pub(super) inbox: Arc<Inbox>,
    pub(super) runtime: Weak<RuntimeInner>,
    pub(super) bus: Arc<EventBus>,
    pub(super) id: AgentId,
    pub(super) events: mpsc::UnboundedReceiver<SessionEvent>,
    pub(super) control: mpsc::UnboundedReceiver<Control>,
    pub(super) live: LiveMap,
    pub(super) generation: u64,
    pub(super) credential: Option<String>,
    pub(super) setup: Option<Arc<dyn super::SessionSetup>>,
    pub(super) rules: StreamRules,
    pub(super) witness: Option<crate::plugins::cli_runs::Witness>,
    pub(super) account: Option<String>,
    pub(super) adopted: Option<MessageId>,
    pub(super) tool_evidence: ToolEvidence,
    pub(super) permissions: Option<Arc<dyn crossagents_core::PermissionHandler>>,
}

/// Turns session events and turn control into published events, coalescing output text.
pub(super) async fn forward_events(ctx: ForwardEvents) {
    let ForwardEvents {
        inbox,
        runtime,
        bus,
        id,
        mut events,
        mut control,
        live,
        generation,
        credential,
        setup,
        mut rules,
        mut witness,
        account,
        adopted,
        mut tool_evidence,
        permissions,
    } = ctx;
    let mut out = Coalescer::default();
    let mut tick = tokio::time::interval(FLUSH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut events_open = true;
    let mut running = adopted;
    let mut turn_agent = bus.store().get_agent(id).await.ok();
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
                    if handle_session_event(&bus, id, event, &mut out, &runtime, generation, &mut rules, &mut tool_evidence, running).await {
                        if let Some(handler) = &permissions {
                            handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                        }
                        if let Some(message_id) = running.take() {
                            learn_model_result(&bus, turn_agent.as_ref(), reason, turn_error.as_deref()).await;
                            publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: reason }).await;
                        }
                        if let (Some(setup), Some(token)) = (&setup, &credential) {
                            setup.revoke_credential(token).await;
                        }
                        set_status(&bus, id, AgentStatus::Error).await;
                        if let Some(inner) = runtime.upgrade() {
                            Runtime { inner }.announce_delivery(id).await;
                        }
                        return;
                    }
                }
                None => {
                    events_open = false;
                    if let Some(handler) = &permissions {
                        handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                    }
                    out.flush(&bus, id).await;
                    settle_tools(&bus, &mut tool_evidence, None, UnknownEvidence::EventStreamLost).await;
                },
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
                        if handle_session_event(&bus, id, event, &mut out, &runtime, generation, &mut rules, &mut tool_evidence, running).await {
                            if let Some(handler) = &permissions {
                                handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                            }
                            if let Some(message_id) = running.take() {
                                learn_model_result(&bus, turn_agent.as_ref(), reason, turn_error.as_deref()).await;
                                publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: reason }).await;
                            }
                            if let (Some(setup), Some(token)) = (&setup, &credential) {
                                setup.revoke_credential(token).await;
                            }
                            set_status(&bus, id, AgentStatus::Error).await;
                            if let Some(inner) = runtime.upgrade() {
                                Runtime { inner }.announce_delivery(id).await;
                            }
                            return;
                        }
                    }
                }
                out.flush(&bus, id).await;
                match ctl {
                    Some(Control::TurnStarted(message_id)) => {
                        running = Some(message_id);
                        turn_agent = bus.store().get_agent(id).await.ok();
                        rules.turn_started();
                        set_status(&bus, id, AgentStatus::Running).await;
                        publish(&bus, EventKind::AgentTurnStarted { id, message_id }).await;
                        inbox.mark_started(message_id);
                        announce_inbox(&bus, id, &live, generation).await;
                    }
                    Some(Control::Compacted) => rules.compacted(),
                    Some(Control::TurnFinished(message_id, result, diff, done)) => {
                        if let Some(handler) = &permissions {
                            handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Vendor).await;
                        }
                        settle_tools(&bus, &mut tool_evidence, Some(message_id), UnknownEvidence::TurnEndedWithoutCompletion).await;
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
                        // The turn loop holds admission until this report is published.
                        // Release the running slot only after its start and output have
                        // been forwarded, and immediately before its terminal event.
                        inbox.finish_turn();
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
                        if let Some(handler) = &permissions {
                            handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded).await;
                        }
                        settle_tools(&bus, &mut tool_evidence, None, UnknownEvidence::SessionEndedWithoutCompletion).await;
                        if let Some(message_id) = running.take() {
                            publish(&bus, EventKind::AgentTurnCompleted { id, message_id, stop_reason: StopReason::Cancelled }).await;
                        }
                        return;
                    }
                    Some(Control::Detached) => {
                        if let Some(handler) = &permissions {
                            handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                        }
                        return;
                    },
                }
            },
            _ = tick.tick() => out.flush(&bus, id).await,
        }
    }
}

async fn settle_tools(
    bus: &EventBus,
    evidence: &mut ToolEvidence,
    turn: Option<MessageId>,
    reason: UnknownEvidence,
) {
    if let Err(error) = evidence.close(bus, turn, reason).await {
        tracing::error!(%error, "cannot persist incomplete tool settlement");
    }
}

/// Returns `true` when the session is gone and forwarding should end.
async fn handle_session_event(
    bus: &Arc<EventBus>,
    id: AgentId,
    event: SessionEvent,
    out: &mut Coalescer,
    runtime: &Weak<RuntimeInner>,
    generation: u64,
    rules: &mut StreamRules,
    evidence: &mut ToolEvidence,
    running: Option<MessageId>,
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
                tokio::spawn(inject(runtime.clone(), id, generation, injections));
            }
            return false;
        }
        _ => {}
    }
    out.flush(bus, id).await;
    let matched = match evidence.observe(bus, running, &event).await {
        Ok(matched) => matched,
        Err(error) => {
            tracing::error!(agent = %id, %error, "cannot persist tool observation");
            settle_tools(bus, evidence, None, UnknownEvidence::EventStreamLost).await;
            false
        }
    };
    if let SessionEventKind::ToolObserved { observation } = &event {
        if matched {
            let tool_text = match &observation.event {
                DriverToolEvent::Started { title, kind, .. } => {
                    Some(format!("{} {title}", kind.as_deref().unwrap_or_default()))
                }
                DriverToolEvent::DetailSnapshot { detail } => Some(format!(
                    "{} {}",
                    detail.command.as_deref().unwrap_or_default(),
                    detail.arguments.as_deref().unwrap_or_default()
                )),
                _ => None,
            };
            if let Some(text) = tool_text {
                let injections = rules.on_tool(&text);
                if !injections.is_empty() {
                    tokio::spawn(inject(runtime.clone(), id, generation, injections));
                }
            }
        }
        return false;
    }
    let kind = match event {
        SessionEventKind::Output { .. } | SessionEventKind::ToolObserved { .. } => unreachable!(),
        SessionEventKind::Started { session_id } => {
            EventKind::AgentSessionStarted { id, session_id }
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
        SessionEventKind::PermissionRequested { .. } => return false,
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
        SessionEventKind::ToolScopeStarted { .. }
        | SessionEventKind::ApprovalDelivered { .. }
        | SessionEventKind::TurnStarted { .. }
        | SessionEventKind::TurnCompleted { .. } => {
            return false;
        }
        SessionEventKind::Exited {
            message,
            cause,
            code,
        } => {
            settle_tools(
                bus,
                evidence,
                None,
                UnknownEvidence::SessionEndedWithoutCompletion,
            )
            .await;
            // The process died on its own: forget the session if it is still ours, and take
            // back what was waiting for it (it would never run).
            let gone = if let Some(inner) = runtime.upgrade() {
                let mut map = inner.live.lock().await;
                match map.get(&id) {
                    Some(l) if l.generation == generation => map.remove(&id),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(gone) = gone {
                let waiting: Vec<MessageId> = crate::lock_unpoisoned(&gone.inbox.waiting)
                    .drain(..)
                    .map(|(m, _)| m)
                    .collect();
                for message_id in waiting {
                    if let Some(inner) = runtime.upgrade() {
                        inner.notice_state.clear_digest_if(id, message_id);
                    }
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
            return true;
        }
    };
    publish(bus, kind).await;
    false
}

#[cfg(test)]
mod tests {
    use crossagents_core::ToolDetail;
    use crossagents_store_sqlite::SqliteStore;

    use super::*;

    #[tokio::test]
    async fn command_detail_forwarding_preserves_driver_output() {
        let bus = Arc::new(EventBus::new(Arc::new(
            SqliteStore::open_in_memory().await.unwrap(),
        )));
        let id = AgentId::new();
        let output = format!("begin{}end", "输出".repeat(10_000));
        let detail = ToolDetail {
            command: Some("print output".into()),
            exit_code: Some(0),
            output: Some(output),
            ..ToolDetail::default()
        };
        use crossagents_core::driver::{DriverToolIdentity, DriverTurnRef};
        use crossagents_core::tool_lifecycle::ToolLifecycle;
        let message_id = MessageId::new();
        let mut evidence =
            ToolEvidence::open(&bus, id, super::super::tool_evidence::SessionOrigin::Opened)
                .await
                .unwrap();
        evidence
            .observe(
                &bus,
                None,
                &SessionEventKind::Started {
                    session_id: "fixture".into(),
                },
            )
            .await
            .unwrap();
        evidence
            .observe(
                &bus,
                Some(message_id),
                &SessionEventKind::TurnStarted { turn_id: None },
            )
            .await
            .unwrap();
        let identity = DriverToolIdentity {
            session_id: Some("fixture".into()),
            turn: DriverTurnRef::SerialPrompt,
            request_id: None,
            call_id: Some("command".into()),
        };
        evidence
            .observe(
                &bus,
                Some(message_id),
                &identity.observe(DriverToolEvent::Started {
                    title: "command".into(),
                    kind: Some("execute".into()),
                    lifecycle: ToolLifecycle::Running,
                }),
            )
            .await
            .unwrap();
        let before = bus.store().latest_event_seq().await.unwrap();
        let mut live = bus.subscribe();
        let mut coalescer = Coalescer::default();
        let mut rules = StreamRules::default();
        let call = identity.observe(DriverToolEvent::DetailSnapshot {
            detail: detail.clone(),
        });
        assert!(
            !handle_session_event(
                &bus,
                id,
                call.into(),
                &mut coalescer,
                &Weak::new(),
                0,
                &mut rules,
                &mut evidence,
                Some(message_id),
            )
            .await
        );
        let event = live.recv().await.unwrap();
        let EventKind::AgentToolObserved {
            detail_snapshot: Some(published),
            key,
            ..
        } = &event.kind
        else {
            panic!("expected tool detail");
        };
        assert!(published == &detail, "driver detail lost output bytes");
        assert_eq!(key.message_id, message_id);
        let persisted = bus.store().events_since(before, 10).await.unwrap();
        assert_eq!(persisted, vec![event]);
    }
}
