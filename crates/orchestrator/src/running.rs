//! Commands agents have started and not finished, followed from their tool-call events, for
//! display: what is going on in a checkout right now.
//!
//! This is not a lock. The hub's checks and `workspace_run` hold the checkout's resources
//! through the executor and wait for whoever holds them, and an
//! event cannot prove that a command bypassed the executor — so what is recorded here never
//! decides whether a check may start. Kept in memory only; after a restart nothing is known
//! to be running.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use crossagents_core::tool_lifecycle::{ToolCallKey, ToolLifecycle};
use crossagents_core::{AgentId, Event, EventKind, MessageId, OutputStream};

/// Activity for current turns only. Kept in memory; after a restart nothing is known.
#[derive(Debug, Default)]
pub(crate) struct AgentActivity {
    by_agent: HashMap<AgentId, TurnActivity>,
}

/// Two hours without any activity suggests an end event that never arrived, while a turn that
/// is long but alive keeps its activity: that is why this counts from the last event and not
/// from the turn's start.
const ACTIVITY_STALE_AFTER_HOURS: i64 = 2;

#[derive(Debug)]
struct TurnActivity {
    started: DateTime<Utc>,
    last: DateTime<Utc>,
    kind: &'static str,
    files: HashSet<String>,
    calls: HashMap<ToolCallKey, &'static str>,
    message_id: Option<MessageId>,
}

impl TurnActivity {
    fn new(ts: DateTime<Utc>) -> Self {
        Self {
            started: ts,
            last: ts,
            kind: "thinking",
            files: HashSet::new(),
            calls: HashMap::new(),
            message_id: None,
        }
    }
}

impl AgentActivity {
    pub(crate) fn push(&mut self, event: &Event) {
        match &event.kind {
            EventKind::AgentTurnCompleted { id, message_id, .. } => {
                if self.by_agent.get(id).is_some_and(|turn| {
                    turn.message_id.is_none_or(|current| current == *message_id)
                }) {
                    self.by_agent.remove(id);
                }
            }
            EventKind::AgentExited { id, .. } => {
                self.by_agent.remove(id);
            }
            EventKind::AgentTurnStarted { id, message_id }
            | EventKind::AgentAdopted {
                id,
                message_id: Some(message_id),
            } => {
                self.by_agent.retain(|_, turn| {
                    event.ts - turn.last < Duration::hours(ACTIVITY_STALE_AFTER_HOURS)
                });
                let mut turn = TurnActivity::new(event.ts);
                turn.message_id = Some(*message_id);
                self.by_agent.insert(*id, turn);
            }
            EventKind::AgentOutput { id, stream, .. } => {
                let turn = self
                    .by_agent
                    .entry(*id)
                    .or_insert_with(|| TurnActivity::new(event.ts));
                turn.last = event.ts;
                turn.kind = match stream {
                    OutputStream::Thought => "thinking",
                    OutputStream::Text => "replying",
                };
            }
            EventKind::AgentToolObserved {
                id,
                key,
                started,
                kind,
                detail_snapshot,
                ..
            } => {
                let Some(turn) = self
                    .by_agent
                    .get_mut(id)
                    .filter(|turn| turn.message_id == Some(key.message_id))
                else {
                    return;
                };
                if *started {
                    let kind = tool_activity(kind.as_deref());
                    turn.calls.entry(key.clone()).or_insert(kind);
                }
                if let Some(kind) = turn.calls.get(key).copied() {
                    turn.last = event.ts;
                    turn.kind = kind;
                    if kind == "edit_files"
                        && let Some(detail) = detail_snapshot
                    {
                        turn.files
                            .extend(detail.changes.iter().map(|change| change.path.clone()));
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn of(&self, agent: AgentId, now: DateTime<Utc>) -> Option<serde_json::Value> {
        self.by_agent
            .get(&agent)
            .filter(|turn| now - turn.last < Duration::hours(ACTIVITY_STALE_AFTER_HOURS))
            .map(|turn| {
                serde_json::json!({
                    "turn_elapsed_seconds": (now - turn.started).num_seconds().max(0),
                    "last_activity_kind": turn.kind,
                    "last_activity_ago_seconds": (now - turn.last).num_seconds().max(0),
                    "files_touched": turn.files.len(),
                })
            })
    }
}

fn tool_activity(kind: Option<&str>) -> &'static str {
    match kind {
        Some("execute") => "run_command",
        Some("edit" | "delete" | "move") => "edit_files",
        Some("read") => "read_files",
        Some("search" | "fetch") => "search",
        Some("think") => "thinking",
        _ => "tool_call",
    }
}

/// A command still going.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Running {
    key: ToolCallKey,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) command: String,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) since: DateTime<Utc>,
}

/// Running commands by agent.
#[derive(Debug, Default)]
pub(crate) struct RunningCommands {
    by_agent: HashMap<AgentId, Vec<Running>>,
    pub(crate) activity: AgentActivity,
}

/// Past it a command whose end was never reported is taken as gone: a command put in the
/// background reports its end long before the command does.
#[cfg(test)]
const STALE_AFTER_HOURS: i64 = 2;

impl RunningCommands {
    pub(crate) fn push(&mut self, event: &Event) {
        self.activity.push(event);
        match &event.kind {
            EventKind::AgentToolObserved {
                id,
                key,
                started,
                kind,
                title,
                lifecycle,
                detail_snapshot,
                ..
            } => {
                if matches!(lifecycle, Some(ToolLifecycle::Terminal { .. })) {
                    if let Some(commands) = self.by_agent.get_mut(id) {
                        commands.retain(|command| &command.key != key);
                    }
                    return;
                }
                if *started
                    && kind.as_deref() == Some("execute")
                    && matches!(
                        lifecycle,
                        Some(ToolLifecycle::Pending | ToolLifecycle::Running)
                    )
                    && self
                        .activity
                        .by_agent
                        .get(id)
                        .is_some_and(|turn| turn.message_id == Some(key.message_id))
                {
                    let commands = self.by_agent.entry(*id).or_default();
                    if !commands.iter().any(|command| &command.key == key) {
                        commands.push(Running {
                            key: key.clone(),
                            command: title.clone().unwrap_or_default(),
                            since: event.ts,
                        });
                    }
                }
                if let Some(command) = self
                    .by_agent
                    .get_mut(id)
                    .and_then(|commands| commands.iter_mut().find(|command| &command.key == key))
                    && let Some(name) = detail_snapshot
                        .as_ref()
                        .and_then(|d| d.command.as_ref())
                        .or(title.as_ref())
                {
                    command.command.clone_from(name);
                }
            }
            EventKind::AgentTurnCompleted { id, message_id, .. } => {
                if let Some(commands) = self.by_agent.get_mut(id) {
                    commands.retain(|command| command.key.message_id != *message_id);
                }
            }
            EventKind::AgentExited { id, .. } => {
                self.by_agent.remove(id);
            }
            _ => {}
        }
    }

    /// What `agent` is running now, for display.
    #[cfg(test)]
    pub(crate) fn of(&self, agent: AgentId, now: DateTime<Utc>) -> Vec<Running> {
        self.by_agent
            .get(&agent)
            .map(|cs| {
                cs.iter()
                    .filter(|c| now - c.since < Duration::hours(STALE_AFTER_HOURS))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Whether a failed check's output has the system saying a file was in use by another
/// process, rather than the code being wrong: what a build running at the same time causes.
/// Only what the operating system says, in any language's tools.
pub(crate) fn in_use_failure(output: &str) -> bool {
    const SIGNS: [&str; 8] = [
        // Windows: ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
        "os error 32",
        "os error 33",
        "being used by another process",
        "另一个程序正在使用此文件",
        // Unix: ETXTBSY, EBUSY.
        "Text file busy",
        "Device or resource busy",
        "EBUSY",
        "ETXTBSY",
    ];
    SIGNS.iter().any(|sign| output.contains(sign))
}

#[cfg(test)]
mod tests {
    use crossagents_core::{EVENT_SCHEMA_VERSION, EventKind, ToolDetail};

    use super::*;

    fn event(kind: EventKind) -> Event {
        Event {
            seq: 0,
            id: uuid::Uuid::new_v4(),
            ts: Utc::now(),
            schema: EVENT_SCHEMA_VERSION,
            kind,
        }
    }

    #[test]
    fn activity_expires_from_last_event_and_is_pruned_on_turn_start() {
        let agent = AgentId::new();
        let other = AgentId::new();
        let now = Utc::now();
        let mut activity = AgentActivity::default();
        let mut start = event(EventKind::AgentOutput {
            id: agent,
            stream: OutputStream::Thought,
            text: "work".into(),
        });
        start.ts = now - Duration::hours(3);
        activity.push(&start);
        let mut recent = event(EventKind::AgentOutput {
            id: agent,
            stream: OutputStream::Text,
            text: "still working".into(),
        });
        recent.ts = now - Duration::minutes(90);
        activity.push(&recent);
        assert_eq!(
            activity.of(agent, now).unwrap()["last_activity_kind"],
            "replying"
        );
        assert!(activity.of(agent, now + Duration::minutes(30)).is_none());
        let mut next = event(EventKind::AgentOutput {
            id: other,
            stream: OutputStream::Thought,
            text: "new".into(),
        });
        next.ts = now + Duration::minutes(30);
        activity.push(&next);
        assert!(activity.by_agent.contains_key(&agent));
        assert!(activity.of(other, next.ts).is_some());
        let mut new_turn = event(EventKind::AgentTurnStarted {
            id: other,
            message_id: crossagents_core::MessageId::new(),
        });
        new_turn.ts = next.ts;
        activity.push(&new_turn);
        assert!(!activity.by_agent.contains_key(&agent));
    }

    fn tool_event(
        key: &ToolCallKey,
        title: Option<&str>,
        kind: Option<&str>,
        lifecycle: Option<ToolLifecycle>,
        detail_snapshot: Option<ToolDetail>,
    ) -> EventKind {
        EventKind::AgentToolObserved {
            id: key.agent_id,
            key: key.clone(),
            started: kind.is_some(),
            title: title.map(str::to_owned),
            kind: kind.map(str::to_owned),
            lifecycle,
            output_delta: None,
            detail_snapshot,
        }
    }

    #[test]
    fn long_silent_tool_preserves_turn_and_file_count() {
        let agent = AgentId::new();
        let now = Utc::now();
        let mut activity = AgentActivity::default();
        let message_id = MessageId::new();
        let key = ToolCallKey {
            agent_id: agent,
            message_id,
            session_instance_id: crossagents_core::tool_lifecycle::SessionInstanceId::new(),
            vendor_call_id: "edit".into(),
        };
        let mut start = event(EventKind::AgentTurnStarted {
            id: agent,
            message_id,
        });
        start.ts = now - Duration::hours(3);
        activity.push(&start);
        let mut call = event(tool_event(
            &key,
            Some("edit"),
            Some("edit"),
            Some(ToolLifecycle::Running),
            None,
        ));
        call.ts = start.ts;
        activity.push(&call);
        let mut update = event(tool_event(
            &key,
            None,
            None,
            Some(ToolLifecycle::Running),
            None,
        ));
        update.ts = now;
        activity.push(&update);
        let state = activity.of(agent, now).unwrap();
        assert_eq!(state["turn_elapsed_seconds"], 10800);
        assert_eq!(state["last_activity_kind"], "edit_files");
    }

    #[test]
    fn a_command_runs_from_its_call_to_its_typed_terminal() {
        use crossagents_core::DriverKind;
        use crossagents_core::tool_lifecycle::{
            FailureEvidence, SessionInstanceId, SuccessEvidence, ToolOutcome,
        };
        let agent = AgentId::new();
        let message_id = MessageId::new();
        let session_instance_id = SessionInstanceId::new();
        let key = |call: &str| ToolCallKey {
            agent_id: agent,
            session_instance_id,
            message_id,
            vendor_call_id: call.into(),
        };
        let mut running = RunningCommands::default();
        running.push(&event(EventKind::AgentTurnStarted {
            id: agent,
            message_id,
        }));
        running.push(&event(tool_event(
            &key("c1"),
            Some("cargo"),
            Some("execute"),
            Some(ToolLifecycle::Running),
            None,
        )));
        running.push(&event(tool_event(
            &key("r1"),
            Some("read"),
            Some("read"),
            Some(ToolLifecycle::Running),
            None,
        )));
        running.push(&event(tool_event(
            &key("c1"),
            None,
            None,
            None,
            Some(ToolDetail {
                command: Some("cargo test --workspace".into()),
                ..ToolDetail::default()
            }),
        )));
        let now = Utc::now();
        let seen = running.of(agent, now);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].command, "cargo test --workspace");
        assert!(running.of(agent, now + Duration::hours(3)).is_empty());
        running.push(&event(tool_event(
            &key("c1"),
            None,
            None,
            None,
            Some(ToolDetail {
                exit_code: Some(0),
                ..ToolDetail::default()
            }),
        )));
        assert_eq!(
            running.of(agent, now).len(),
            1,
            "display detail cannot settle a call"
        );
        running.push(&event(tool_event(
            &key("c1"),
            None,
            None,
            Some(ToolLifecycle::Terminal {
                outcome: ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorCompleted {
                        driver: DriverKind::CodexNative,
                    },
                },
            }),
            None,
        )));
        assert!(running.of(agent, now).is_empty());
        running.push(&event(tool_event(
            &key("c2"),
            Some("npm test"),
            Some("execute"),
            Some(ToolLifecycle::Pending),
            None,
        )));
        assert_eq!(running.of(agent, now).len(), 1);
        let old_key = ToolCallKey {
            message_id: MessageId::new(),
            ..key("c2")
        };
        let failure = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Failed {
                evidence: FailureEvidence::VendorFailed {
                    driver: DriverKind::CodexNative,
                },
            },
        };
        running.push(&event(tool_event(
            &old_key,
            None,
            None,
            Some(failure),
            None,
        )));
        assert_eq!(running.of(agent, now).len(), 1);
        running.push(&event(tool_event(
            &key("c2"),
            None,
            None,
            Some(failure),
            None,
        )));
        assert!(running.of(agent, now).is_empty());
    }

    #[test]
    fn a_file_in_use_is_told_apart_from_a_failing_test() {
        assert!(in_use_failure(
            "error: failed to remove file: 另一个程序正在使用此文件，进程无法访问。 (os error 32)"
        ));
        assert!(in_use_failure("cannot execute: Text file busy"));
        assert!(!in_use_failure(
            "test pipeline::lands ... FAILED\nassertion `left == right` failed"
        ));
        // The linker could not open a file: maybe one in use, maybe not. A hint only.
        let lnk = "LINK : fatal error LNK1104: 无法打开文件“…\\adopt-4ea7e29f8329f9ed.exe”";
        assert!(!in_use_failure(lnk));
    }
}
