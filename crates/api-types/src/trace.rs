//! A run's story by task, folded from events only: from the store
//! for the API, or from `logs/events-*.jsonl` with no hub running. Workers are removed when
//! their task ends; their events stay, and so does this.

use std::collections::{HashMap, HashSet};

use crossagents_core::exec::ExecutionOutcome;
use crossagents_core::tool_lifecycle::{
    LifecycleRecord, McpRequestKey, MergeResult, ToolCallKey, ToolLifecycle, ToolOutcome,
    UnknownEvidence,
};
use crossagents_core::{
    AgentId, AgentStatus, Event, EventKind, HumanItem, HumanItemKind, MessageId, RunId, StopReason,
    TaskId,
};

use crate::{
    CheckTrace, CommandTrace, CommandTraceEvidence, DispatchTrace, LaneMark, LaneMarkKind,
    LaneTrace, McpExecutionTrace, McpRequestTrace, RunTrace, Spent, StatusTrace, TaskTrace,
    TurnTrace,
};

/// A context below this many tokens is too small for a drop to mean a compaction.
const COMPACT_FROM: u64 = 20_000;

/// Characters of a failed command's output kept.
const TAIL: usize = 600;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Lane {
    Lead,
    Task(TaskId),
}

/// An agent's session totals, to turn cumulative usage reports into increments.
#[derive(Default)]
struct Session {
    tokens: u64,
    usd: f64,
    /// Context tokens in use at the last report, to spot a compaction.
    used: u64,
}

/// Folds events into the trace of `run`.
pub struct Tracer {
    run: RunId,
    trace: RunTrace,
    lanes: HashMap<AgentId, Lane>,
    tasks: HashMap<TaskId, usize>,
    sessions: HashMap<AgentId, Session>,
    /// Commands still waiting for their details: tool call id → (lane, index).
    commands: HashMap<(AgentId, String), Option<(Lane, usize)>>,
    legacy_seen: HashSet<(AgentId, String)>,
    keyed_commands: HashMap<ToolCallKey, (Lane, usize)>,
    turn_lanes: HashMap<(AgentId, MessageId), Lane>,
    mcp_requests: HashMap<McpRequestKey, (Lane, usize)>,
}

impl Tracer {
    pub fn new(run: RunId) -> Self {
        Self {
            run,
            trace: RunTrace {
                run_id: Some(run),
                ..RunTrace::default()
            },
            lanes: HashMap::new(),
            tasks: HashMap::new(),
            sessions: HashMap::new(),
            commands: HashMap::new(),
            legacy_seen: HashSet::new(),
            keyed_commands: HashMap::new(),
            turn_lanes: HashMap::new(),
            mcp_requests: HashMap::new(),
        }
    }

    fn task_mut(&mut self, id: TaskId, key: &str) -> &mut TaskTrace {
        let index = *self.tasks.entry(id).or_insert_with(|| {
            self.trace.tasks.push(TaskTrace {
                task_id: Some(id),
                key: key.to_owned(),
                ..TaskTrace::default()
            });
            self.trace.tasks.len() - 1
        });
        &mut self.trace.tasks[index]
    }

    fn lane_mut(&mut self, lane: Lane) -> &mut LaneTrace {
        match lane {
            Lane::Lead => &mut self.trace.lead,
            Lane::Task(id) => {
                let index = self.tasks[&id];
                &mut self.trace.tasks[index].lane
            }
        }
    }

    fn join(&mut self, agent: AgentId, lane: Lane) {
        self.lanes.insert(agent, lane);
        let lane = self.lane_mut(lane);
        if !lane.agents.contains(&agent) {
            lane.agents.push(agent);
        }
    }

    pub fn push(&mut self, event: &Event) {
        match &event.kind {
            EventKind::RunCreated { run } if run.id == self.run => {
                self.join(run.planner, Lane::Lead);
            }
            // The lead goes on to lead another run: what it does next is not ours.
            EventKind::RunCreated { run } => {
                if self.lanes.get(&run.planner) == Some(&Lane::Lead) {
                    self.lanes.remove(&run.planner);
                }
            }
            EventKind::TaskStatusChanged {
                run_id,
                id,
                key,
                to,
                assignee,
                from,
            } if *run_id == self.run => {
                let task = self.task_mut(*id, key);
                task.status = Some(*to);
                task.statuses.push(StatusTrace {
                    at: event.ts,
                    from: *from,
                    to: *to,
                    agent: *assignee,
                });
                if let Some(agent) = assignee {
                    self.join(*agent, Lane::Task(*id));
                }
            }
            EventKind::TaskRerouted {
                run_id,
                id,
                key,
                to,
                reason,
            } if *run_id == self.run => {
                self.task_mut(*id, key).rerouted.push(reason.clone());
                self.join(*to, Lane::Task(*id));
            }
            // Every dispatch: which accounts were weighed, best first, and why (§2.8).
            EventKind::TaskRouted {
                run_id,
                id,
                key,
                account,
                candidates,
            } if *run_id == self.run => {
                self.task_mut(*id, key).dispatches.push(DispatchTrace {
                    at: event.ts,
                    account: account.clone(),
                    candidates: candidates.clone(),
                });
            }
            EventKind::TaskHandedOff { run_id, handoff } if *run_id == self.run => {
                let (id, to) = (handoff.task_id, handoff.to);
                self.task_mut(id, &handoff.task_key)
                    .handoffs
                    .push(handoff.clone());
                self.join(to, Lane::Task(id));
            }
            EventKind::TaskChecked {
                run_id,
                id,
                key,
                expected_commands,
                checks,
            } if *run_id == self.run => {
                self.task_mut(*id, key).checks.push(CheckTrace {
                    at: event.ts,
                    expected_commands: expected_commands.clone(),
                    checks: checks.clone(),
                });
            }
            EventKind::TaskCommand {
                run_id,
                id,
                key,
                by,
                command,
                execution_id,
                outcome,
                duration_ms,
            } if *run_id == self.run => {
                self.task_mut(*id, key);
                self.lane_mut(Lane::Task(*id)).commands.push(CommandTrace {
                    agent: *by,
                    command: command.clone(),
                    evidence: match execution_id {
                        Some(execution_id) if *outcome != ExecutionOutcome::default() => {
                            CommandTraceEvidence::LocalExecutor {
                                execution_id: *execution_id,
                                outcome: *outcome,
                            }
                        }
                        _ => CommandTraceEvidence::Unknown { checker: true },
                    },
                    duration_ms: Some(*duration_ms),
                    at: event.ts,
                    output_tail: None,
                });
            }
            EventKind::RunLanded { id, landing } if *id == self.run => {
                self.trace.landed = Some(landing.clone());
            }
            EventKind::HumanAsked { item } | EventKind::HumanAnswered { item }
                if item.run_id == Some(self.run) && item.kind == HumanItemKind::Question =>
            {
                let asked = matches!(event.kind, EventKind::HumanAsked { .. });
                let (kind, text) = if asked {
                    (LaneMarkKind::Asked, Some(item.text.clone()))
                } else {
                    (LaneMarkKind::Answered, item.answer.clone())
                };
                let lane = self.human_lane(item);
                self.lane_mut(lane).marks.push(LaneMark {
                    at: event.ts,
                    agent: item.from,
                    kind,
                    text,
                });
            }
            _ => self.push_agent(event),
        }
    }

    /// Where a question to the person goes: its task's lane, else its asker's, else the lead's.
    fn human_lane(&self, item: &HumanItem) -> Lane {
        if let Some(id) = item.task_id
            && self.tasks.contains_key(&id)
        {
            return Lane::Task(id);
        }
        self.lanes.get(&item.from).copied().unwrap_or(Lane::Lead)
    }

    fn push_tool_observation(&mut self, event: &Event) {
        let EventKind::AgentToolObserved {
            id,
            key,
            started,
            title,
            kind,
            lifecycle,
            output_delta,
            detail_snapshot,
        } = &event.kind
        else {
            return;
        };
        if key.agent_id != *id {
            return;
        }
        if *started && kind.as_deref() == Some("execute") && !self.keyed_commands.contains_key(key)
        {
            let Some(&lane) = self.turn_lanes.get(&(key.agent_id, key.message_id)) else {
                return;
            };
            let Some(lifecycle) = lifecycle else {
                return;
            };
            let commands = &mut self.lane_mut(lane).commands;
            commands.push(CommandTrace {
                agent: *id,
                command: title.clone().unwrap_or_default(),
                evidence: CommandTraceEvidence::VendorTool {
                    key: key.clone(),
                    lifecycle: *lifecycle,
                },
                duration_ms: None,
                at: event.ts,
                output_tail: None,
            });
            let index = commands.len() - 1;
            self.keyed_commands.insert(key.clone(), (lane, index));
        }
        let Some(&(lane, index)) = self.keyed_commands.get(key) else {
            return;
        };
        let command = &mut self.lane_mut(lane).commands[index];
        let CommandTraceEvidence::VendorTool {
            key: previous_key,
            lifecycle: previous,
        } = &mut command.evidence
        else {
            return;
        };
        if let Some(lifecycle) = lifecycle {
            let mut record = LifecycleRecord::new(previous_key.clone(), *previous);
            if matches!(
                record.observe(key, *lifecycle),
                MergeResult::Stale | MergeResult::Conflict | MergeResult::IdentityMismatch
            ) {
                return;
            }
            *previous = *record.lifecycle();
        }
        if let Some(detail) = detail_snapshot {
            if let Some(text) = &detail.command {
                command.command.clone_from(text);
            }
            command.duration_ms = detail.duration_ms.or(command.duration_ms);
            if let Some(output) = &detail.output {
                command.output_tail = Some(tail(output));
            }
        }
        if let Some(delta) = output_delta {
            let mut output = command.output_tail.take().unwrap_or_default();
            output.push_str(delta);
            command.output_tail = Some(tail(&output));
        }
    }

    fn push_mcp(&mut self, event: &Event) {
        match &event.kind {
            EventKind::AgentMcpRequest {
                key,
                tool,
                lifecycle,
            } => {
                if *lifecycle == ToolLifecycle::Pending && !self.mcp_requests.contains_key(key) {
                    let Some(&lane) = self.lanes.get(&key.agent_id) else {
                        return;
                    };
                    let requests = &mut self.lane_mut(lane).mcp_requests;
                    requests.push(McpRequestTrace {
                        key: Some(key.clone()),
                        agent: key.agent_id,
                        tool: tool.clone(),
                        at: event.ts,
                        lifecycle: *lifecycle,
                        caller_disconnected: false,
                        execution: None,
                    });
                    let index = requests.len() - 1;
                    self.mcp_requests.insert(key.clone(), (lane, index));
                } else if let Some(&(lane, index)) = self.mcp_requests.get(key) {
                    let request = &mut self.lane_mut(lane).mcp_requests[index];
                    let mut record = LifecycleRecord::new(key.clone(), request.lifecycle);
                    if record.observe(key, *lifecycle) == MergeResult::Applied {
                        request.lifecycle = *record.lifecycle();
                    }
                }
            }
            EventKind::AgentMcpExecution {
                key,
                tool,
                lifecycle,
            } => {
                let Some(&(lane, index)) = self.mcp_requests.get(&key.request) else {
                    return;
                };
                let request = &mut self.lane_mut(lane).mcp_requests[index];
                if request.tool.as_ref() != Some(tool) {
                    return;
                }
                match &mut request.execution {
                    None if *lifecycle == ToolLifecycle::Running => {
                        request.execution = Some(McpExecutionTrace {
                            key: key.clone(),
                            started_at: event.ts,
                            completed_at: None,
                            lifecycle: *lifecycle,
                        });
                    }
                    Some(execution) => {
                        let mut record =
                            LifecycleRecord::new(execution.key.clone(), execution.lifecycle);
                        if record.observe(key, *lifecycle) == MergeResult::Applied {
                            execution.lifecycle = *record.lifecycle();
                            if matches!(execution.lifecycle, ToolLifecycle::Terminal { .. }) {
                                execution.completed_at = Some(event.ts);
                            }
                        }
                    }
                    _ => {}
                }
            }
            EventKind::AgentMcpCallerDisconnected { key } => {
                if let Some(&(lane, index)) = self.mcp_requests.get(key) {
                    self.lane_mut(lane).mcp_requests[index].caller_disconnected = true;
                }
            }
            _ => {}
        }
    }

    fn push_agent(&mut self, event: &Event) {
        if matches!(
            event.kind,
            EventKind::AgentMcpRequest { .. }
                | EventKind::AgentMcpExecution { .. }
                | EventKind::AgentMcpCallerDisconnected { .. }
        ) {
            self.push_mcp(event);
            return;
        }
        let Some(agent) = event.kind.agent_id() else {
            return;
        };
        if matches!(event.kind, EventKind::AgentToolObserved { .. }) {
            self.push_tool_observation(event);
            return;
        }
        let Some(&lane) = self.lanes.get(&agent) else {
            return;
        };
        match &event.kind {
            EventKind::AgentToolUsed { tool, .. } => {
                self.lane_mut(lane).mcp_requests.push(McpRequestTrace {
                    key: None,
                    agent,
                    tool: Some(tool.clone()),
                    at: event.ts,
                    lifecycle: ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown {
                            evidence: UnknownEvidence::LegacyMissingEvidence,
                        },
                    },
                    caller_disconnected: false,
                    execution: None,
                });
            }
            EventKind::AgentTurnStarted { message_id, .. } => {
                self.commands.retain(|(owner, _), _| *owner != agent);
                self.turn_lanes.insert((agent, *message_id), lane);
                self.lane_mut(lane).turns.push(TurnTrace {
                    agent,
                    message_id: *message_id,
                    started_at: event.ts,
                    completed_at: None,
                    stop_reason: None,
                    error: None,
                });
            }
            EventKind::AgentTurnCompleted {
                message_id,
                stop_reason,
                ..
            } => {
                if let Some(turn) = self
                    .lane_mut(lane)
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|t| t.message_id == *message_id)
                {
                    turn.completed_at = Some(event.ts);
                    turn.stop_reason = Some(*stop_reason);
                }
            }
            EventKind::AgentError { message, .. } | EventKind::AgentExited { message, .. } => {
                if let Some(turn) = self
                    .lane_mut(lane)
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|t| t.agent == agent)
                {
                    turn.error.get_or_insert_with(|| message.clone());
                }
            }
            EventKind::AgentToolCall {
                tool_call_id,
                title,
                kind,
                ..
            } if kind.as_deref() == Some("execute") => {
                if self.commands.contains_key(&(agent, tool_call_id.clone())) {
                    return;
                }
                let commands = &mut self.lane_mut(lane).commands;
                commands.push(CommandTrace {
                    agent,
                    command: title.clone(),
                    evidence: CommandTraceEvidence::Unknown { checker: false },
                    duration_ms: None,
                    at: event.ts,
                    output_tail: None,
                });
                let index = commands.len() - 1;
                let identity = (agent, tool_call_id.clone());
                let address = self
                    .legacy_seen
                    .insert(identity.clone())
                    .then_some((lane, index));
                self.commands.insert(identity, address);
            }
            EventKind::AgentToolDetail {
                tool_call_id,
                detail,
                ..
            } => {
                let Some(&Some((lane, index))) = self.commands.get(&(agent, tool_call_id.clone()))
                else {
                    return;
                };
                let command = &mut self.lane_mut(lane).commands[index];
                if let Some(text) = &detail.command {
                    command.command = text.clone();
                }
                command.duration_ms = detail.duration_ms.or(command.duration_ms);
                if let Some(output) = &detail.output {
                    command.output_tail = Some(tail(output));
                }
            }
            EventKind::AgentStatusChanged {
                to: AgentStatus::Starting,
                ..
            } => {
                self.sessions.remove(&agent);
            }
            EventKind::AgentModelChanged {
                model,
                effort,
                from_model,
                from_effort,
                ..
            } => {
                let name = |m: &Option<String>, e: &Option<String>| {
                    let m = m.as_deref().unwrap_or("默认");
                    match e {
                        Some(e) => format!("{m} ({e})"),
                        None => m.to_owned(),
                    }
                };
                let text = format!(
                    "{} → {}",
                    name(from_model, from_effort),
                    name(model, effort)
                );
                self.lane_mut(lane).marks.push(LaneMark {
                    at: event.ts,
                    agent,
                    kind: LaneMarkKind::ModelChanged,
                    text: Some(text),
                });
            }
            EventKind::AgentUsage {
                used,
                cost_usd,
                tokens,
                ..
            } => {
                let session = self.sessions.entry(agent).or_default();
                // No event says a context was compacted: a sharp drop of what is in use within
                // one session is one.
                let before = session.used;
                session.used = *used;
                let compacted = before >= COMPACT_FROM && *used > 0 && *used * 10 <= before * 6;
                let now_tokens = tokens.as_ref().map_or(session.tokens, |t| t.total);
                let now_usd = cost_usd.unwrap_or(session.usd);
                let add = Spent {
                    tokens: now_tokens.saturating_sub(session.tokens),
                    cost_usd: (now_usd - session.usd).max(0.0),
                };
                session.tokens = now_tokens;
                session.usd = now_usd;
                let spent = &mut self.lane_mut(lane).spent;
                spent.tokens += add.tokens;
                spent.cost_usd += add.cost_usd;
                self.trace.spent.tokens += add.tokens;
                self.trace.spent.cost_usd += add.cost_usd;
                if compacted {
                    self.lane_mut(lane).marks.push(LaneMark {
                        at: event.ts,
                        agent,
                        kind: LaneMarkKind::Compacted,
                        text: Some(format!("{}k → {}k", before / 1000, used / 1000)),
                    });
                }
            }
            _ => {}
        }
    }

    /// The trace, each task with its first failure.
    pub fn finish(mut self) -> RunTrace {
        for task in &mut self.trace.tasks {
            task.first_failure = first_failure(task);
        }
        self.trace
    }
}

/// The earliest failed check, failed command, or failed turn, in words.
fn first_failure(task: &TaskTrace) -> Option<String> {
    let checks = task.checks.iter().filter(|c| !c.passed()).map(|c| {
        let failed = c.checks.iter().find(|r| !r.passed());
        let what = failed.map_or("a check".to_owned(), |r| {
            format!("`{}` ({})", r.command, r.outcome.description())
        });
        (c.at, format!("acceptance check did not pass: {what}"))
    });
    let commands = task.lane.commands.iter().filter_map(|c| {
        c.evidence
            .checker_problem()
            .map(|problem| (c.at, format!("`{}` {problem}", c.command)))
    });
    let turns = task
        .lane
        .turns
        .iter()
        .filter_map(|t| match (&t.error, t.stop_reason) {
            (Some(error), _) => Some((t.started_at, format!("a turn failed: {error}"))),
            (None, Some(reason @ (StopReason::Error | StopReason::Interrupted))) => Some((
                t.started_at,
                format!("a turn ended {reason:?}").to_lowercase(),
            )),
            _ => None,
        });
    checks
        .chain(commands)
        .chain(turns)
        .min_by_key(|(at, _)| *at)
        .map(|(_, what)| what)
}

fn tail(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= TAIL {
        return text.to_owned();
    }
    format!(
        "…{}",
        chars[chars.len() - TAIL..].iter().collect::<String>()
    )
}

fn date_of(name: &str) -> Option<chrono::NaiveDate> {
    let date = name.strip_prefix("events-")?.strip_suffix(".jsonl")?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// Every event of `logs/` in order (`events-*.jsonl`, oldest day first). Lines that do not
/// parse (one half-written by a running hub) are skipped.
pub fn read_log(dir: &std::path::Path) -> std::io::Result<Vec<Event>> {
    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            date_of(&name).map(|date| (date, e.path()))
        })
        .collect();
    files.sort();
    let mut events = Vec::new();
    for (_, path) in files {
        let text = std::fs::read_to_string(path)?;
        events.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<Event>(line).ok()),
        );
    }
    events.sort_by_key(|e| e.seq);
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use crossagents_core::exec::{
        Completion, ExecutionPhase, ExecutionReceipt, NotStartedReason, RootExit, TreeDisposition,
    };
    use crossagents_core::{
        CheckResult, EVENT_SCHEMA_VERSION, MessageId, TaskStatus, TokenUsage, ToolDetail,
        ToolStatus,
    };

    struct Script {
        events: Vec<Event>,
        at: chrono::DateTime<Utc>,
    }

    impl Script {
        fn push(&mut self, kind: EventKind) {
            self.at += Duration::seconds(1);
            self.events.push(Event {
                seq: self.events.len() as u64 + 1,
                id: uuid::Uuid::now_v7(),
                ts: self.at,
                schema: EVENT_SCHEMA_VERSION,
                kind,
            });
        }
    }

    #[test]
    fn actual_mcp_receipt_stays_with_its_admission_lane_and_keeps_disconnect_independent() {
        use crossagents_core::exec::ExecutionId;
        use crossagents_core::tool_lifecycle::{McpExecutionKey, McpRequestId, SuccessEvidence};
        let (run, original_task, next_task, agent) =
            (RunId::new(), TaskId::new(), TaskId::new(), AgentId::new());
        let key = McpRequestKey {
            agent_id: agent,
            session_instance_id: None,
            request_id: McpRequestId::new(),
        };
        let execution = McpExecutionKey {
            request: key.clone(),
            execution_id: ExecutionId::new(),
        };
        let mut s = Script {
            events: vec![],
            at: Utc::now(),
        };
        let assign = |id, name: &str| EventKind::TaskStatusChanged {
            run_id: run,
            id,
            key: name.into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(agent),
        };
        s.push(assign(original_task, "a"));
        s.push(EventKind::AgentToolUsed {
            id: agent,
            tool: "legacy".into(),
            ok: true,
        });
        s.push(EventKind::AgentMcpRequest {
            key: key.clone(),
            tool: Some("whoami".into()),
            lifecycle: ToolLifecycle::Pending,
        });
        s.push(EventKind::AgentMcpExecution {
            key: execution.clone(),
            tool: "whoami".into(),
            lifecycle: ToolLifecycle::Running,
        });
        s.push(assign(next_task, "b"));
        s.push(EventKind::AgentMcpCallerDisconnected { key: key.clone() });
        let confirmed = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded {
                evidence: SuccessEvidence::McpResult,
            },
        };
        s.push(EventKind::AgentMcpExecution {
            key: execution.clone(),
            tool: "whoami".into(),
            lifecycle: confirmed,
        });
        let unknown = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::McpTransportLost,
            },
        };
        s.push(EventKind::AgentMcpRequest {
            key,
            tool: Some("whoami".into()),
            lifecycle: unknown,
        });
        let mut tracer = Tracer::new(run);
        for event in &s.events {
            tracer.push(event);
        }
        let trace = tracer.finish();
        let requests = &trace.tasks[0].lane.mcp_requests;
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].lifecycle,
            ToolLifecycle::Terminal {
                outcome: ToolOutcome::Unknown {
                    evidence: UnknownEvidence::LegacyMissingEvidence
                }
            }
        );
        assert!(requests[0].key.is_none() && requests[0].execution.is_none());
        assert_eq!(requests[1].lifecycle, unknown);
        assert!(requests[1].caller_disconnected);
        let trace_execution = requests[1].execution.as_ref().unwrap();
        assert_eq!(trace_execution.key, execution);
        assert_eq!(trace_execution.lifecycle, confirmed);
        assert!(trace.tasks[1].lane.mcp_requests.is_empty());
        assert!(trace.tasks.iter().all(|task| task.lane.commands.is_empty()));
    }

    #[test]
    fn folds_a_task_with_its_turns_commands_checks_and_spend() {
        let (run, task, worker, other) =
            (RunId::new(), TaskId::new(), AgentId::new(), AgentId::new());
        let mut s = Script {
            events: Vec::new(),
            at: Utc::now(),
        };
        let turn = MessageId::new();
        s.push(EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(worker),
        });
        s.push(EventKind::AgentTurnStarted {
            id: worker,
            message_id: turn,
        });
        s.push(EventKind::AgentToolCall {
            id: worker,
            tool_call_id: "t1".into(),
            title: "cargo test".into(),
            kind: Some("execute".into()),
            status: ToolStatus::InProgress,
        });
        s.push(EventKind::AgentToolDetail {
            id: worker,
            tool_call_id: "t1".into(),
            detail: ToolDetail {
                command: Some("cargo test -p auth".into()),
                exit_code: Some(101),
                duration_ms: Some(9000),
                output: Some("test result: FAILED. 2 failed".into()),
                ..ToolDetail::default()
            },
        });
        let usage = |total: u64, usd: f64| EventKind::AgentUsage {
            id: worker,
            used: 0,
            size: 0,
            cost_usd: Some(usd),
            tokens: Some(TokenUsage {
                total,
                ..TokenUsage::default()
            }),
        };
        s.push(usage(1000, 0.10));
        s.push(usage(3000, 0.30));
        s.push(EventKind::AgentTurnCompleted {
            id: worker,
            message_id: turn,
            stop_reason: StopReason::EndTurn,
        });
        // Another agent's events are not this run's.
        s.push(EventKind::AgentTurnStarted {
            id: other,
            message_id: MessageId::new(),
        });
        s.push(EventKind::TaskChecked {
            run_id: run,
            id: task,
            key: "a".into(),
            expected_commands: vec!["cargo test".into()],
            checks: vec![CheckResult::new(
                "cargo test".into(),
                ExecutionReceipt::new(ExecutionOutcome::Started {
                    pid: None,
                    root: RootExit::Exited { code: 101 },
                    tree: TreeDisposition::Empty,
                    completion: Completion::Finished,
                }),
                String::new(),
            )],
        });

        s.push(EventKind::TaskHandedOff {
            run_id: run,
            handoff: crossagents_core::Handoff {
                id: crossagents_core::HandoffId::new(),
                run_id: run,
                task_id: task,
                task_key: "a".into(),
                kind: crossagents_core::HandoffKind::Reassign,
                from: Some(worker),
                from_name: Some("rex".into()),
                to: other,
                to_name: "w-abc123-a".into(),
                template: Some("ada".into()),
                reason: None,
                goal: "g".into(),
                files: vec!["a.rs".into()],
                summary: None,
                decisions: Vec::new(),
                open_questions: Vec::new(),
                context_tokens: None,
                fresh: true,
                outcome: None,
                at: Utc::now(),
            },
        });

        let mut tracer = Tracer::new(run);
        for e in &s.events {
            tracer.push(e);
        }
        let trace = tracer.finish();
        assert_eq!(trace.tasks.len(), 1);
        let a = &trace.tasks[0];
        assert_eq!(a.key, "a");
        // Each handoff is a node of the task; its new worker joins the task's lane.
        assert_eq!(a.handoffs.len(), 1);
        assert_eq!(a.handoffs[0].files, ["a.rs"]);
        assert_eq!(a.lane.agents, [worker, other]);

        assert_eq!(a.lane.turns.len(), 1);
        assert_eq!(a.lane.turns[0].stop_reason, Some(StopReason::EndTurn));
        let cmd = &a.lane.commands[0];
        assert_eq!(
            (cmd.command.as_str(), cmd.evidence.exit_code()),
            ("cargo test -p auth", None)
        );
        assert_eq!(
            cmd.evidence,
            CommandTraceEvidence::Unknown { checker: false }
        );
        assert!(cmd.output_tail.as_deref().unwrap().contains("FAILED"));
        assert_eq!(a.lane.spent.tokens, 3000);
        assert!((trace.spent.cost_usd - 0.30).abs() < 1e-9);
        // The historical vendor detail does not establish a local execution outcome.
        assert_eq!(
            a.first_failure.as_deref(),
            Some("acceptance check did not pass: `cargo test` (exited 101)")
        );
    }

    #[test]
    fn command_trace_retains_receipts_and_does_not_infer_legacy_exits() {
        let (run, task, by) = (RunId::new(), TaskId::new(), AgentId::new());
        let mut s = Script {
            events: Vec::new(),
            at: Utc::now(),
        };
        let receipts = [
            ExecutionReceipt::new(ExecutionOutcome::NotStarted {
                phase: ExecutionPhase::Acquire,
                reason: NotStartedReason::LockTimeout,
            }),
            ExecutionReceipt::new(ExecutionOutcome::Started {
                pid: None,
                root: RootExit::Exited { code: 75 },
                tree: TreeDisposition::Empty,
                completion: Completion::Finished,
            }),
        ];
        for receipt in &receipts {
            s.push(EventKind::TaskCommand {
                run_id: run,
                id: task,
                key: "a".into(),
                by,
                command: "check".into(),
                execution_id: Some(receipt.id),
                outcome: receipt.outcome,
                duration_ms: 50,
            });
        }
        let mut old = serde_json::to_value(s.events.last().unwrap()).unwrap();
        let data = old["data"].as_object_mut().unwrap();
        data.remove("execution_id");
        data.remove("outcome");
        data.insert("exit_code".into(), 75.into());
        s.events.push(serde_json::from_value(old.clone()).unwrap());
        let mut partial = old.clone();
        partial["data"]["execution_id"] = serde_json::to_value(receipts[0].id).unwrap();
        s.events.push(serde_json::from_value(partial).unwrap());
        old["data"]["outcome"] = serde_json::to_value(receipts[1].outcome).unwrap();
        s.events.push(serde_json::from_value(old).unwrap());
        let mut tracer = Tracer::new(run);
        for event in &s.events {
            tracer.push(event);
        }
        let trace = tracer.finish();
        let commands = &trace.tasks[0].lane.commands;
        for (command, receipt) in commands.iter().zip(&receipts) {
            assert_eq!(
                command.evidence,
                CommandTraceEvidence::LocalExecutor {
                    execution_id: receipt.id,
                    outcome: receipt.outcome,
                }
            );
        }
        assert_eq!(commands[0].evidence.exit_code(), None);
        assert_eq!(commands[1].evidence.exit_code(), Some(75));
        assert_eq!(commands.len(), 5);
        for command in &commands[2..] {
            assert_eq!(
                command.evidence,
                CommandTraceEvidence::Unknown { checker: true }
            );
            assert_eq!(command.evidence.exit_code(), None);
            assert!(command.evidence.checker_problem().is_some());
        }
        for command in commands {
            let wire = serde_json::to_value(command).unwrap();
            for field in [
                "exit_code",
                "passed",
                "execution_id",
                "outcome",
                "tool_call_key",
                "tool_lifecycle",
                "checker",
            ] {
                assert!(wire.get(field).is_none(), "obsolete field {field}");
            }
        }
    }

    #[test]
    fn vendor_commands_use_only_explicit_keyed_lifecycle_evidence() {
        use crossagents_core::driver::DriverKind;
        use crossagents_core::tool_lifecycle::{
            FailureEvidence, SessionInstanceId, SuccessEvidence,
        };
        let (run, task, next, worker) =
            (RunId::new(), TaskId::new(), TaskId::new(), AgentId::new());
        let mut s = Script {
            events: vec![],
            at: Utc::now(),
        };
        let assign = |id, key: &str| EventKind::TaskStatusChanged {
            run_id: run,
            id,
            key: key.into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(worker),
        };
        let first = ToolCallKey {
            agent_id: worker,
            session_instance_id: SessionInstanceId::new(),
            message_id: MessageId::new(),
            vendor_call_id: "reused".into(),
        };
        let second = ToolCallKey {
            message_id: MessageId::new(),
            ..first.clone()
        };
        let started = |key: &ToolCallKey| EventKind::AgentToolObserved {
            id: worker,
            key: key.clone(),
            started: true,
            title: Some("echo result".into()),
            kind: Some("execute".into()),
            lifecycle: Some(ToolLifecycle::Running),
            output_delta: None,
            detail_snapshot: None,
        };
        let observe = |key: &ToolCallKey, lifecycle, output: &str| EventKind::AgentToolObserved {
            id: worker,
            key: key.clone(),
            started: false,
            title: None,
            kind: None,
            lifecycle: Some(lifecycle),
            output_delta: Some(output.into()),
            detail_snapshot: None,
        };
        let success = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded {
                evidence: SuccessEvidence::VendorExitZero {
                    driver: DriverKind::CodexNative,
                },
            },
        };
        let failure = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Failed {
                evidence: FailureEvidence::VendorExit {
                    driver: DriverKind::CodexNative,
                    code: std::num::NonZeroI32::new(7).unwrap(),
                },
            },
        };
        s.push(assign(task, "first"));
        s.push(EventKind::AgentTurnStarted {
            id: worker,
            message_id: first.message_id,
        });
        s.push(started(&first));
        s.push(observe(&first, ToolLifecycle::Running, "first "));
        s.push(assign(next, "next"));
        s.push(EventKind::AgentTurnStarted {
            id: worker,
            message_id: second.message_id,
        });
        s.push(started(&second));
        s.push(observe(&second, failure, "second"));
        s.push(observe(&first, success, "done"));
        s.push(observe(&first, failure, "conflicting result"));

        let mut tracer = Tracer::new(run);
        for event in s.events {
            let persisted: Event =
                serde_json::from_value(serde_json::to_value(event).unwrap()).unwrap();
            tracer.push(&persisted);
        }
        let trace = tracer.finish();
        for (lane, key, lifecycle, exit, output) in [
            (&trace.tasks[0].lane, first, success, 0, "first done"),
            (&trace.tasks[1].lane, second, failure, 7, "second"),
        ] {
            assert_eq!(lane.commands.len(), 1);
            let cmd = &lane.commands[0];
            assert_eq!(
                cmd.evidence,
                CommandTraceEvidence::VendorTool { key, lifecycle }
            );
            assert_eq!(cmd.evidence.exit_code(), Some(exit));
            assert_eq!(cmd.output_tail.as_deref(), Some(output));
            assert!(cmd.evidence.checker_problem().is_none());
            assert!(lane.mcp_requests.is_empty());
        }
        assert!(trace.tasks.iter().all(|task| task.first_failure.is_none()));
    }

    #[test]
    fn check_trace_requires_actual_outcomes_and_full_command_coverage() {
        let (run, task) = (RunId::new(), TaskId::new());
        let mut s = Script {
            events: Vec::new(),
            at: Utc::now(),
        };
        let check = CheckResult::new(
            "one".into(),
            ExecutionReceipt::new(ExecutionOutcome::Started {
                pid: None,
                root: RootExit::Exited { code: 0 },
                tree: TreeDisposition::Empty,
                completion: Completion::Finished,
            }),
            String::new(),
        );
        for expected_commands in [vec!["one".into()], vec!["one".into(), "two".into()]] {
            s.push(EventKind::TaskChecked {
                run_id: run,
                id: task,
                key: "a".into(),
                expected_commands,
                checks: vec![check.clone()],
            });
        }
        let mut old = serde_json::to_value(&s.events[0]).unwrap();
        let data = old["data"].as_object_mut().unwrap();
        data.remove("expected_commands");
        data.insert("passed".into(), true.into());
        data.insert(
            "checks".into(),
            serde_json::json!([{
                "command": "one", "passed": true, "exit_code": 0, "output": ""
            }]),
        );
        s.events.push(serde_json::from_value(old).unwrap());
        let mut tracer = Tracer::new(run);
        for event in &s.events {
            tracer.push(event);
        }
        let trace = tracer.finish();
        let checks = &trace.tasks[0].checks;
        assert!(checks[0].passed());
        assert!(!checks[1].passed());
        assert!(!checks[2].passed());
        assert_eq!(checks[2].checks[0].outcome, ExecutionOutcome::default());
        for check in checks {
            let wire = serde_json::to_value(check).unwrap();
            assert!(wire.get("passed").is_none());
        }
    }

    /// Every dispatch says which accounts were weighed, best first, and why (§2.8): the
    /// trace keeps the order so `run trace` can explain the choice after the fact.
    #[test]
    fn a_dispatch_keeps_the_account_order_and_why() {
        let (run, task, worker) = (RunId::new(), TaskId::new(), AgentId::new());
        let mut s = Script {
            events: Vec::new(),
            at: Utc::now(),
        };
        s.push(EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(worker),
        });
        s.push(EventKind::TaskRouted {
            run_id: run,
            id: task,
            key: "a".into(),
            account: Some("codex-b".into()),
            candidates: vec![
                crossagents_core::AccountCandidate {
                    account: "codex-b".into(),
                    reason:
                        "its five_hour window resets first: used first so its quota is not lost"
                            .into(),
                },
                crossagents_core::AccountCandidate {
                    account: "codex-a".into(),
                    reason: "it failed (its limit is reached): last resort, not dropped".into(),
                },
            ],
        });

        let mut tracer = Tracer::new(run);
        for e in &s.events {
            tracer.push(e);
        }
        let trace = tracer.finish();
        let dispatch = &trace.tasks[0].dispatches[0];
        assert_eq!(dispatch.account.as_deref(), Some("codex-b"));
        let ranked: Vec<&str> = dispatch
            .candidates
            .iter()
            .map(|c| c.account.as_str())
            .collect();
        assert_eq!(ranked, ["codex-b", "codex-a"]);
        assert!(dispatch.candidates[0].reason.contains("resets first"));
        assert!(dispatch.candidates[1].reason.contains("last resort"));
    }

    /// The swimlane's nodes: each status change, a model switch, a compaction (a sharp drop
    /// of the context in use), a question to the person and its answer, and the landing.
    #[test]
    fn keeps_the_swimlane_nodes() {
        let (run, task, worker) = (RunId::new(), TaskId::new(), AgentId::new());
        let mut s = Script {
            events: Vec::new(),
            at: Utc::now(),
        };
        s.push(EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(worker),
        });
        let usage = |used: u64| EventKind::AgentUsage {
            id: worker,
            used,
            size: 200_000,
            cost_usd: None,
            tokens: None,
        };
        s.push(usage(150_000));
        s.push(usage(170_000));
        s.push(usage(40_000));
        s.push(usage(45_000));
        s.push(EventKind::AgentModelChanged {
            id: worker,
            model: Some("opus".into()),
            effort: Some("high".into()),
            from_model: Some("sonnet".into()),
            from_effort: None,
        });
        let item = |status, answer: Option<&str>| HumanItem {
            id: "q1".into(),
            kind: HumanItemKind::Question,
            from: worker,
            run_id: Some(run),
            task_id: Some(task),
            text: "用哪个库？".into(),
            detail: None,
            options: Vec::new(),
            default: None,
            timeout_at: None,
            status,
            answer: answer.map(Into::into),
            answered_at: None,
            action: None,
            created_at: Utc::now(),
        };
        s.push(EventKind::HumanAsked {
            item: item(crossagents_core::HumanItemStatus::Open, None),
        });
        s.push(EventKind::HumanAnswered {
            item: item(crossagents_core::HumanItemStatus::Answered, Some("serde")),
        });
        s.push(EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Running,
            to: TaskStatus::Verifying,
            assignee: Some(worker),
        });
        s.push(EventKind::RunLanded {
            id: run,
            landing: crossagents_core::Landing {
                mode: crossagents_core::LandMode::Squash,
                by: "person".into(),
                reference: "abc123".into(),
                at: Utc::now(),
            },
        });

        let mut tracer = Tracer::new(run);
        for e in &s.events {
            tracer.push(e);
        }
        let trace = tracer.finish();
        let a = &trace.tasks[0];
        let steps: Vec<_> = a.statuses.iter().map(|st| (st.from, st.to)).collect();
        assert_eq!(
            steps,
            [
                (TaskStatus::Pending, TaskStatus::Running),
                (TaskStatus::Running, TaskStatus::Verifying)
            ]
        );
        let marks: Vec<_> = a
            .lane
            .marks
            .iter()
            .map(|m| (m.kind, m.text.clone().unwrap_or_default()))
            .collect();
        assert_eq!(
            marks,
            [
                (LaneMarkKind::Compacted, "170k → 40k".to_owned()),
                (
                    LaneMarkKind::ModelChanged,
                    "sonnet → opus (high)".to_owned()
                ),
                (LaneMarkKind::Asked, "用哪个库？".to_owned()),
                (LaneMarkKind::Answered, "serde".to_owned()),
            ]
        );
        assert_eq!(trace.landed.map(|l| l.reference).as_deref(), Some("abc123"));
    }
}
