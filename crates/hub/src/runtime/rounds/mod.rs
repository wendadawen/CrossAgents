//! Agent turns as rounds: what started each turn, what it used and whether it decided
//! something. The hub watches the event stream; when a turn ends it publishes one
//! `agent.round` for it. Nothing here changes what an agent does.
//!
//! What a round can and cannot say:
//! - The counts of a session are measured from the session's start (`agent.status_changed` to
//!   `starting`, the same boundary `usage.rs` uses). A hub that restarted or took over an agent
//!   has not seen that start: the agent's first turn then reports no usage, and later turns
//!   report their growth.
//! - Notices come from `notice.carried`, written when the hub marks them carried. A round takes
//!   a notice only if that event reaches it while its message is still in the round or waiting
//!   for its turn; one that arrives after the turn has ended is dropped.
//! - A hub restart loses what it had in memory. A message queued before the restart and run
//!   after it has no source and no notices in its round, and a turn the hub ends during
//!   recovery (the `TurnCompleted` it writes for the interrupted turn) is recorded as a round
//!   with no source either. Those rounds say less than the others; nothing else changes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use crossagents_core::tool_lifecycle::{
    McpExecutionKey, SessionInstanceId, ToolLifecycle, ToolOutcome,
};
use crossagents_core::{
    AgentId, AgentStatus, Event, EventBus, EventKind, EventSink, MessageId, MessageSource,
    RoundNotice, RoundSource, TokenUsage,
};
use tokio::sync::mpsc;

/// Carried notices kept for messages not yet in a turn. Past this the table is emptied: a
/// fallback against a leak, since a normal wake takes its entry within moments.
const CARRIED_LIMIT: usize = 10_000;

/// Messages whose turn has ended, remembered so a `notice.carried` that arrives late is
/// dropped instead of kept for ever.
const ENDED_LIMIT: usize = 4_096;

/// Whether a hub tool, once it succeeds, counts as a decision: it changes a task's, a run's or
/// the shared notes' state, sends a message, asks a person, submits a plan, lands work, and so
/// on. A round in which none did is a round without a decision.
///
/// Only the tools listed here count. Every other tool counts for nothing, so a turn that
/// changed state only through an unlisted tool is recorded as undecided: that miss is
/// accepted. A new hub tool that changes state is listed here when it is added. Reads
/// (`task_list`, `workspace_read`, ...), progress reports (`task_progress`), and checks
/// (`checks_run`, `workspace_run`) that only record what they saw do not count.
pub(crate) fn decides(tool: &str) -> bool {
    matches!(
        tool,
        // Messages and questions to people and teammates.
        "agent_send"
            | "message_withdraw"
            | "human_ask"
            | "human_notify"
            | "task_ask"
            | "task_answer"
            // Shared notes and branch sync.
            | "note_write"
            | "branch_sync"
            // Reminders and watches the agent sets for itself.
            | "remind_set"
            | "remind_cancel"
            | "watch"
            | "watch_cancel"
            // Plans, runs and landing.
            | "run_next"
            | "plan_submit"
            | "run_land"
            | "run_finish"
            | "run_apply"
            // Task state.
            | "task_create"
            | "task_update"
            | "task_assign"
            | "task_cancel"
            | "task_complete"
            | "task_fail"
            | "task_accept"
            | "task_verify"
            | "task_rework"
            | "task_drop"
            | "review_request"
            | "review_submit"
            // Other agents and issues.
            | "agent_spawn"
            | "agent_retire"
            | "agent_set_model"
            | "agent_interrupt"
    )
}

/// Reminders and watches reach an agent as notices under these topics (`notices.rs`).
fn is_reminder_topic(topic: &str) -> bool {
    topic.starts_with("reminder:") || topic.starts_with("watch:")
}

/// Who sent a message, for the round's sources. A notice that a reminder or watch woke is a
/// reminder, not a plain notice.
fn source_of(from: Option<&MessageSource>, reminder: bool) -> RoundSource {
    match from {
        // No source: a person.
        None | Some(MessageSource::Human | MessageSource::Answer { .. }) => RoundSource::Human,
        Some(MessageSource::Agent { agent_id }) => RoundSource::Teammate {
            agent_id: *agent_id,
        },
        Some(MessageSource::Orchestrator { run_id, task_id }) => RoundSource::Orchestrator {
            run_id: *run_id,
            task_id: *task_id,
        },
        Some(MessageSource::Notice) if reminder => RoundSource::Reminder,
        Some(MessageSource::Notice) => RoundSource::Notice,
    }
}

/// What the hub accepted for a message that waits for its turn.
struct Waiting {
    id: AgentId,
    from: Option<MessageSource>,
}

/// A steered message waits for the model to read it, bound to its accepting turn.
struct PendingSteer {
    waiting: Waiting,
    parent: MessageId,
}

/// The notices a message carries, from `notice.carried`.
struct Carry {
    id: AgentId,
    /// Some of them are a reminder's or a watch's.
    reminder: bool,
    notices: Vec<RoundNotice>,
}

/// What a turn gathered so far.
#[derive(Default)]
struct Round {
    message_ids: Vec<MessageId>,
    sources: Vec<RoundSource>,
    notices: Vec<RoundNotice>,
    tools: Vec<String>,
    /// Executions observed starting during this round in its authenticated session.
    executions: HashSet<McpExecutionKey>,
    decided: bool,
    prompt_via_file: bool,
}

impl Round {
    /// Takes a message into the round: its source the first time, and its notices. A message
    /// already in the round only adds its notices.
    fn join(&mut self, message: MessageId, waiting: Option<Waiting>, carry: Option<Carry>) {
        if self.message_ids.contains(&message) {
            if let Some(carry) = carry {
                self.take_notices(carry.notices);
            }
            return;
        }
        self.message_ids.push(message);
        if let Some(waiting) = waiting {
            let reminder = carry.as_ref().is_some_and(|c| c.reminder);
            let source = source_of(waiting.from.as_ref(), reminder);
            if !self.sources.contains(&source) {
                self.sources.push(source);
            }
        }
        if let Some(carry) = carry {
            self.take_notices(carry.notices);
        }
    }

    /// Adds notices, each (line, class) once.
    fn take_notices(&mut self, notices: Vec<RoundNotice>) {
        for notice in notices {
            if !self.notices.contains(&notice) {
                self.notices.push(notice);
            }
        }
    }
}

#[derive(Default)]
struct Lane {
    round: Round,
    session_instance_id: Option<SessionInstanceId>,
    /// The session's cumulative counts as last reported. Zero from the session's start; unknown
    /// until the hub has seen one (after a restart or a takeover).
    last: Option<TokenUsage>,
    /// `last` when the current turn started.
    start: Option<TokenUsage>,
    /// Whether the agent reported usage since the current turn started.
    usage_in_turn: bool,
}

/// The per-agent state behind the rounds. Feed it events in order with [`Rounds::observe`].
#[derive(Default)]
pub(crate) struct Rounds {
    lanes: HashMap<AgentId, Lane>,
    waiting: HashMap<MessageId, Waiting>,
    steers: HashMap<MessageId, PendingSteer>,
    early_reads: HashMap<MessageId, AgentId>,
    carried: HashMap<MessageId, Carry>,
    /// Messages whose turn has ended, oldest first.
    ended: VecDeque<MessageId>,
    ended_set: HashSet<MessageId>,
}

/// The counts of a session that has just started.
fn session_start() -> TokenUsage {
    TokenUsage {
        requests: Some(0),
        ..TokenUsage::default()
    }
}

impl Rounds {
    /// Feeds one event; returns the `agent.round` it ends, if it ends a turn.
    pub(crate) fn observe(&mut self, kind: &EventKind) -> Option<EventKind> {
        match kind {
            EventKind::AgentInput {
                id,
                message_id,
                from,
                ..
            } => {
                self.waiting.insert(
                    *message_id,
                    Waiting {
                        id: *id,
                        from: from.clone(),
                    },
                );
            }
            EventKind::NoticeCarried {
                id,
                message_id,
                notices,
            } => {
                let reminder = notices.iter().any(|n| is_reminder_topic(&n.topic));
                let carry = Carry {
                    id: *id,
                    reminder,
                    notices: notices
                        .iter()
                        .map(|n| RoundNotice {
                            line: n.line.clone(),
                            class: n.class,
                        })
                        .collect(),
                };
                // A message already in its agent's round takes these now; otherwise they wait
                // for its turn. A later one for the same message replaces this one. One that
                // comes after its turn has ended is dropped: nothing would take it.
                match self
                    .lanes
                    .get_mut(id)
                    .filter(|lane| lane.round.message_ids.contains(message_id))
                {
                    Some(lane) => lane.round.take_notices(carry.notices),
                    None if self.ended_set.contains(message_id) => {}
                    None => {
                        if self.carried.len() >= CARRIED_LIMIT {
                            self.carried.clear();
                        }
                        self.carried.insert(*message_id, carry);
                    }
                }
            }
            EventKind::AgentSteered {
                id,
                message_id,
                from,
                parent_message_id,
                ..
            } => {
                let current = self
                    .lanes
                    .get(id)
                    .and_then(|lane| lane.round.message_ids.first())
                    .copied();
                // Historical events lack a parent. Only those use the current round
                // at the acceptance event's position in the log.
                let parent = (*parent_message_id).or(current);
                if let Some(parent) = parent.filter(|parent| Some(*parent) == current) {
                    let pending = PendingSteer {
                        waiting: Waiting {
                            id: *id,
                            from: from.clone(),
                        },
                        parent,
                    };
                    self.steers.insert(*message_id, pending);
                    if self.early_reads.remove(message_id) == Some(*id) {
                        self.read_steer(*id, *message_id);
                    }
                } else {
                    self.early_reads.remove(message_id);
                    self.end_messages(&[*message_id]);
                }
            }
            EventKind::AgentInputWithdrawn { message_id, .. }
            | EventKind::AgentInputRefused { message_id, .. } => {
                self.waiting.remove(message_id);
                self.carried.remove(message_id);
                self.early_reads.remove(message_id);
                self.steers.remove(message_id);
                self.end_messages(&[*message_id]);
            }
            EventKind::AgentTurnStarted { id, message_id } => {
                let (waiting, carry) = (
                    self.waiting.remove(message_id),
                    self.carried.remove(message_id),
                );
                let lane = self.lanes.entry(*id).or_default();
                lane.start = lane.last.clone();
                lane.usage_in_turn = false;
                lane.round.join(*message_id, waiting, carry);
            }
            EventKind::AgentSteerRead { id, message_id } => {
                if self.steers.contains_key(message_id) {
                    self.read_steer(*id, *message_id);
                } else if !self.ended_set.contains(message_id)
                    && !self
                        .lanes
                        .get(id)
                        .is_some_and(|lane| lane.round.message_ids.contains(message_id))
                {
                    // Drivers can report a read before the write acknowledgement. Join
                    // only after the acceptance identifies its source and parent.
                    if self.early_reads.len() >= CARRIED_LIMIT {
                        self.early_reads.clear();
                    }
                    self.early_reads.insert(*message_id, *id);
                }
            }
            EventKind::AgentToolSession {
                id,
                session_instance_id,
                ..
            } => {
                self.lanes.entry(*id).or_default().session_instance_id = Some(*session_instance_id);
            }
            EventKind::AgentMcpExecution {
                key,
                tool,
                lifecycle,
            } => {
                let Some(lane) = self.lanes.get_mut(&key.request.agent_id) else {
                    return None;
                };
                if key.request.session_instance_id.is_none()
                    || key.request.session_instance_id != lane.session_instance_id
                    || lane.round.message_ids.is_empty()
                {
                    return None;
                }
                let round = &mut lane.round;
                match lifecycle {
                    ToolLifecycle::Running => {
                        if round.executions.insert(key.clone()) && !round.tools.contains(tool) {
                            round.tools.push(tool.clone());
                        }
                    }
                    ToolLifecycle::Terminal { outcome } if round.executions.remove(key) => {
                        round.decided |=
                            matches!(outcome, ToolOutcome::Succeeded { .. }) && decides(tool);
                    }
                    _ => {}
                }
            }
            EventKind::AgentPromptViaFile { id } => {
                self.lanes.entry(*id).or_default().round.prompt_via_file = true;
            }
            EventKind::AgentStatusChanged {
                id,
                to: AgentStatus::Starting,
                ..
            } => {
                self.lanes.entry(*id).or_default().last = Some(session_start());
            }
            EventKind::AgentUsage {
                id,
                tokens: Some(tokens),
                ..
            } => {
                let lane = self.lanes.entry(*id).or_default();
                lane.last = Some(tokens.clone());
                lane.usage_in_turn = true;
            }
            EventKind::AgentTurnCompleted { id, message_id, .. } => {
                let (waiting, carry) = (
                    self.waiting.remove(message_id),
                    self.carried.remove(message_id),
                );
                let lane = self.lanes.entry(*id).or_default();
                lane.round.join(*message_id, waiting, carry);
                let tokens = if lane.usage_in_turn {
                    growth(lane.start.as_ref(), lane.last.as_ref())
                } else {
                    None
                };
                let round = std::mem::take(&mut lane.round);
                lane.start = None;
                lane.usage_in_turn = false;
                self.end_messages(&round.message_ids);
                let unread: Vec<_> = self
                    .steers
                    .iter()
                    .filter(|(_, steer)| steer.waiting.id == *id && steer.parent == *message_id)
                    .map(|(message, _)| *message)
                    .collect();
                for message in &unread {
                    self.steers.remove(message);
                }
                self.end_messages(&unread);
                self.early_reads.retain(|_, agent| *agent != *id);
                return Some(EventKind::AgentRound {
                    id: *id,
                    message_ids: round.message_ids,
                    sources: round.sources,
                    notices: round.notices,
                    tokens,
                    tools: round.tools,
                    decided: round.decided,
                    prompt_via_file: round.prompt_via_file,
                });
            }
            EventKind::AgentRemoved { id, .. } => self.forget(*id),
            EventKind::AgentUpdated { agent } if agent.archived_at.is_some() => {
                self.forget(agent.id)
            }
            _ => {}
        }
        None
    }

    fn read_steer(&mut self, id: AgentId, message: MessageId) {
        let Some(steer) = self.steers.remove(&message) else {
            return;
        };
        if steer.waiting.id != id {
            return;
        }
        if let Some(lane) = self
            .lanes
            .get_mut(&id)
            .filter(|lane| lane.round.message_ids.first() == Some(&steer.parent))
        {
            lane.round
                .join(message, Some(steer.waiting), self.carried.remove(&message));
        }
    }

    /// Remembers that these messages' turn has ended.
    fn end_messages(&mut self, messages: &[MessageId]) {
        for message in messages {
            if self.ended_set.insert(*message) {
                self.ended.push_back(*message);
            }
        }
        while self.ended.len() > ENDED_LIMIT {
            if let Some(old) = self.ended.pop_front() {
                self.ended_set.remove(&old);
            }
        }
    }

    /// Drops what an agent that is gone (removed, or archived) still had in the table.
    fn forget(&mut self, id: AgentId) {
        self.lanes.remove(&id);
        self.waiting.retain(|_, waiting| waiting.id != id);
        self.carried.retain(|_, carry| carry.id != id);
        self.steers.retain(|_, steer| steer.waiting.id != id);
        self.early_reads.retain(|_, agent| *agent != id);
    }
}

/// The model usage between two readings of a session's cumulative counts. Without a reading
/// from before the turn there is no baseline, so the turn reports none. A count that went down
/// means a new session started in between, so the later reading is all of its growth.
fn growth(start: Option<&TokenUsage>, end: Option<&TokenUsage>) -> Option<TokenUsage> {
    let (start, end) = (start?, end?);
    let fell = end.input < start.input
        || end.cached_input < start.cached_input
        || end.cache_write_input < start.cache_write_input
        || end.output < start.output
        || end.reasoning_output < start.reasoning_output
        || end.total < start.total;
    if fell {
        return Some(end.clone());
    }
    let requests = match (end.requests, start.requests) {
        (Some(end), Some(start)) if end >= start => Some(end - start),
        _ => None,
    };
    Some(TokenUsage {
        input: end.input - start.input,
        cached_input: end.cached_input - start.cached_input,
        cache_write_input: end.cache_write_input - start.cache_write_input,
        output: end.output - start.output,
        reasoning_output: end.reasoning_output - start.reasoning_output,
        total: end.total - start.total,
        requests,
    })
}

/// The event sink that keeps the rounds. It sends each round it ends to the task that
/// publishes it ([`publish_rounds`]); the bus calls it after the event is stored, so nothing
/// is held across a publish.
pub(crate) struct RoundSink {
    rounds: Mutex<Rounds>,
    tx: mpsc::UnboundedSender<EventKind>,
}

impl RoundSink {
    /// The sink, and the receiver for the rounds it ends.
    pub(crate) fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<EventKind>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let sink = Self {
            rounds: Mutex::new(Rounds::default()),
            tx,
        };
        (Arc::new(sink), rx)
    }
}

#[async_trait]
impl EventSink for RoundSink {
    async fn handle(&self, event: &Event) {
        let ended = crate::lock_unpoisoned(&self.rounds).observe(&event.kind);
        if let Some(kind) = ended {
            // The receiver ends with the hub; a round then has nowhere to go.
            let _ = self.tx.send(kind);
        }
    }
}

/// Publishes the rounds the sink ends, in order, until the bus is gone. Holds the bus weakly:
/// the bus holds the sink, which holds the sender this task waits on.
pub(crate) fn publish_rounds(bus: Weak<EventBus>, mut rx: mpsc::UnboundedReceiver<EventKind>) {
    tokio::spawn(async move {
        while let Some(kind) = rx.recv().await {
            let Some(bus) = bus.upgrade() else { break };
            if let Err(err) = bus.publish(kind).await {
                tracing::warn!(error = %err, "cannot publish an agent round");
            }
        }
    });
}

#[cfg(test)]
mod tests;
