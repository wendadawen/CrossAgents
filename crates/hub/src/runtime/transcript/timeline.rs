//! Lifecycle timeline entries folded alongside turns: handoffs, teammate segments, and lead rounds.

use std::collections::HashMap;

use crossagents_api_types::TimelineEntry;
use crossagents_core::{AgentId, Event, EventKind, RunId, WorkId};

#[derive(Debug, Clone)]
pub(super) struct LedRound {
    work_id: Option<WorkId>,
    round: u32,
    title: String,
    ended: bool,
}

#[derive(Debug, Default)]
pub(super) struct LifecycleState {
    agent: Option<AgentId>,
    led_runs: HashMap<RunId, LedRound>,
    work_rounds: HashMap<Option<WorkId>, u32>,
}

impl LifecycleState {
    pub(super) fn for_agent(agent: AgentId) -> Self {
        Self {
            agent: Some(agent),
            ..Self::default()
        }
    }

    pub(super) fn matches_agent(&self, id: AgentId) -> bool {
        self.agent.is_none_or(|me| me == id)
    }

    pub(super) fn push(&mut self, event: &Event, entries: &mut Vec<TimelineEntry>) -> bool {
        match &event.kind {
            EventKind::AgentSegmentStarted {
                id,
                run_id,
                task_id,
                key,
                title,
                role,
                session_id,
            } => {
                if self.matches_agent(*id) {
                    entries.push(TimelineEntry::SegmentStarted {
                        id: format!("segment-start-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        run_id: *run_id,
                        task_id: *task_id,
                        key: key.clone(),
                        title: title.clone(),
                        role: *role,
                        session_id: session_id.clone(),
                    });
                }
                true
            }
            EventKind::AgentSegmentEnded {
                id,
                run_id,
                task_id,
                key,
                title,
                role,
                status,
                session_id,
            } => {
                if self.matches_agent(*id) {
                    entries.push(TimelineEntry::SegmentEnded {
                        id: format!("segment-end-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        run_id: *run_id,
                        task_id: *task_id,
                        key: key.clone(),
                        title: title.clone(),
                        role: *role,
                        status: *status,
                        session_id: session_id.clone(),
                    });
                }
                true
            }
            EventKind::RunCreated { run } => {
                if self.matches_agent(run.planner) && !self.led_runs.contains_key(&run.id) {
                    let count = self.work_rounds.entry(run.work_id).or_insert(0);
                    *count += 1;
                    let round = *count;
                    self.led_runs.insert(
                        run.id,
                        LedRound {
                            work_id: run.work_id,
                            round,
                            title: run.title.clone(),
                            ended: false,
                        },
                    );
                    entries.push(TimelineEntry::RoundStarted {
                        id: format!("round-start-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        run_id: run.id,
                        work_id: run.work_id,
                        round,
                        title: run.title.clone(),
                    });
                }
                true
            }
            EventKind::RunStatusChanged { id, to, note, .. } => {
                if to.is_terminal()
                    && let Some(round) = self.led_runs.get_mut(id)
                    && !round.ended
                {
                    round.ended = true;
                    entries.push(TimelineEntry::RoundEnded {
                        id: format!("round-end-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        run_id: *id,
                        work_id: round.work_id,
                        round: round.round,
                        title: round.title.clone(),
                        status: *to,
                        note: note.clone(),
                    });
                }
                true
            }
            EventKind::TaskHandedOff { run_id, handoff } => {
                let included = self.agent.is_none_or(|me| {
                    handoff.to == me
                        || handoff.from == Some(me)
                        || self.led_runs.contains_key(run_id)
                });
                if included {
                    entries.push(TimelineEntry::Handoff {
                        id: format!("handoff-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        run_id: *run_id,
                        handoff: Box::new(handoff.clone()),
                    });
                }
                true
            }
            _ => false,
        }
    }
}

pub(super) fn non_turn_approx_bytes(entry: &TimelineEntry) -> usize {
    match entry {
        TimelineEntry::Notice { message, .. } => 128 + message.len(),
        TimelineEntry::ModelSwitch { .. } | TimelineEntry::Turn(_) => 128,
        TimelineEntry::Handoff { handoff, .. } => {
            256 + handoff.goal.len()
                + handoff.summary.as_ref().map_or(0, String::len)
                + handoff.reason.as_ref().map_or(0, String::len)
                + handoff.files.iter().map(String::len).sum::<usize>()
                + handoff.decisions.iter().map(String::len).sum::<usize>()
                + handoff.open_questions.iter().map(String::len).sum::<usize>()
        }
        TimelineEntry::SegmentStarted {
            key,
            title,
            session_id,
            ..
        }
        | TimelineEntry::SegmentEnded {
            key,
            title,
            session_id,
            ..
        } => 160 + key.len() + title.len() + session_id.as_ref().map_or(0, String::len),
        TimelineEntry::RoundStarted { title, .. } => 128 + title.len(),
        TimelineEntry::RoundEnded { title, note, .. } => {
            128 + title.len() + note.as_ref().map_or(0, String::len)
        }
    }
}
