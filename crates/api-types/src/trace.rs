//! A run's story by task, folded from events only: from the store
//! for the API, or from `logs/events-*.jsonl` with no hub running. Workers are removed when
//! their task ends; their events stay, and so does this.

use std::collections::{HashMap, HashSet};

use crossagents_core::exec::ExecutionOutcome;
use crossagents_core::tool_lifecycle::{McpRequestKey, ToolCallKey};
use crossagents_core::{
    AgentId, Event, EventKind, HumanItem, HumanItemKind, MessageId, RunId, StopReason, TaskId,
};

use crate::{
    CheckTrace, CommandTrace, CommandTraceEvidence, DispatchTrace, LaneMark, LaneMarkKind,
    LaneTrace, RunTrace, StatusTrace, TaskTrace,
};

mod agent;
mod log;
#[cfg(test)]
mod tests;

pub use log::read_log;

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
