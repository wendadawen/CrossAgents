use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crossagents_core::{
    Agent, AgentId, Capabilities, ClaimRole, DeliveryStatus, DiffSource, DriverKind, Handoff,
    MessageId, MessageSource, OutputStream, QueuedReason, RunId, RunStatus, StopReason, TaskId,
    TaskStatus, WorkId,
};

use crossagents_core::tool_lifecycle::{ToolCallKey, ToolLifecycle};

/// A session's conversation, rebuilt from its events as a single chronological timeline.
/// `GET /v1/agents/{key}/transcript`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Transcript {
    pub agent: Agent,
    /// The driver the agent runs on; `None` if its plugin is no longer configured.
    pub driver: Option<DriverKind>,
    /// What that driver can do; clients show operations by these flags.
    pub capabilities: Option<Capabilities>,
    /// What the session is doing with messages right now, from the same inbox the hub
    /// admits them into: `state` is `idle`, `starting`, `turn` or `held`, and `queued`
    /// counts the messages that have not started. A client shows "busy" as
    /// `state != idle` and "next" as `queued`, instead of working either out itself.
    #[serde(default)]
    pub delivery: DeliveryStatus,
    /// Unified chronological timeline, oldest first, strictly ordered by event `seq`.
    /// Carries turns, system/driver notices (including pre-turn startup warnings and
    /// errors/exits), and model switches uniformly so nothing is dropped outside a turn.
    pub entries: Vec<TimelineEntry>,
    /// Canonical input content for the page, the active execution and the pending queue.
    pub messages: Vec<MessageReceipt>,
    /// The inbox's actual waiting order, independently of the page.
    pub pending: Vec<MessageId>,
    /// The running execution when its anchor is outside the requested page.
    pub active_turn: Option<TranscriptTurn>,
    /// Read reports already persisted for steers whose acceptance has not arrived yet.
    pub early_steer_reads: Vec<(MessageId, DateTime<Utc>)>,
    /// Latest context usage the agent reported.
    pub usage: Option<TranscriptUsage>,
    /// What the conversation has spent: this agent and every teammate on its team, as far
    /// as they report cost. `None` when none of them reports any.
    #[serde(default)]
    #[ts(optional)]
    pub conversation_cost_usd: Option<f64>,
    /// The work group that owns this session. Solo sessions have no group.
    #[serde(default)]
    #[ts(optional)]
    pub work_id: Option<crossagents_core::WorkId>,
    /// The other members of its work group; empty for solo sessions.
    #[serde(default)]
    pub team: Vec<crossagents_core::AgentId>,
    /// The last event folded in; follow `GET /v1/events?agent=…&since=<last_seq>` from here.
    #[ts(type = "number")]
    pub last_seq: u64,
    /// Total timeline entries in the full conversation (populated on paginated queries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub total_entries: Option<usize>,
    /// True when older entries exist before `entries[0]` (populated on paginated queries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_more: Option<bool>,
}

impl Transcript {
    /// Iterates over the conversation's turns in chronological order.
    pub fn turns(&self) -> impl Iterator<Item = &TranscriptTurn> {
        self.entries.iter().filter_map(TimelineEntry::as_turn)
    }

    /// The newest error notice recorded on this timeline, if any.
    pub fn latest_error(&self) -> Option<(&str, Option<&AgentExit>)> {
        self.entries.iter().rev().find_map(|entry| match entry {
            TimelineEntry::Notice {
                level: TimelineNoticeLevel::Error,
                message,
                exit,
                ..
            } => Some((message.as_str(), exit.as_ref())),
            _ => None,
        })
    }
}

/// Severity of a first-class non-turn timeline notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TimelineNoticeLevel {
    Info,
    Warning,
    Error,
}

/// One first-class entry on a session's chronological timeline, keyed and ordered by event `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum TimelineEntry {
    Receipt {
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        message_id: MessageId,
    },
    /// A permission request's independent receipt, optionally correlated by the
    /// vendor protocol to a tool call. It is never a tool execution result.
    Approval {
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        receipt: crossagents_core::tool_lifecycle::ApprovalReceipt,
        request_kind: String,
        title: String,
        link: Option<crossagents_core::tool_lifecycle::ProtocolToolCallLink>,
    },
    Turn(Box<TranscriptTurn>),
    InputRefused {
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        message_id: MessageId,
        text: String,
        from: Option<MessageSource>,
        reason: QueuedReason,
    },
    /// A successful steer whose parent cannot be located in the recorded history.
    UnattachedSteer {
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        message_id: MessageId,
        parent_message_id: Option<MessageId>,
        from: Option<MessageSource>,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<crossagents_core::Attachment>>", optional)]
        attachments: Vec<crossagents_core::Attachment>,
        read_at: Option<DateTime<Utc>>,
    },
    Notice {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        level: TimelineNoticeLevel,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit: Option<AgentExit>,
    },
    ModelSwitch {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        model: Option<String>,
        effort: Option<String>,
        from_model: Option<String>,
        from_effort: Option<String>,
    },
    Handoff {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        run_id: RunId,
        handoff: Box<Handoff>,
    },
    SegmentStarted {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        run_id: RunId,
        task_id: TaskId,
        key: String,
        title: String,
        role: ClaimRole,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        session_id: Option<String>,
    },
    SegmentEnded {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        run_id: RunId,
        task_id: TaskId,
        key: String,
        title: String,
        role: ClaimRole,
        status: TaskStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        session_id: Option<String>,
    },
    RoundStarted {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        work_id: Option<WorkId>,
        round: u32,
        title: String,
    },
    RoundEnded {
        id: String,
        #[ts(type = "number")]
        seq: u64,
        at: DateTime<Utc>,
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        work_id: Option<WorkId>,
        round: u32,
        title: String,
        status: RunStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        note: Option<String>,
    },
}

impl TimelineEntry {
    pub fn seq(&self) -> u64 {
        match self {
            Self::Turn(turn) => turn.seq,
            Self::Receipt { seq, .. }
            | Self::Approval { seq, .. }
            | Self::InputRefused { seq, .. }
            | Self::UnattachedSteer { seq, .. }
            | Self::Notice { seq, .. }
            | Self::ModelSwitch { seq, .. }
            | Self::Handoff { seq, .. }
            | Self::SegmentStarted { seq, .. }
            | Self::SegmentEnded { seq, .. }
            | Self::RoundStarted { seq, .. }
            | Self::RoundEnded { seq, .. } => *seq,
        }
    }

    pub fn at(&self) -> DateTime<Utc> {
        match self {
            Self::Turn(turn) => turn.started_at,
            Self::Receipt { at, .. }
            | Self::Approval { at, .. }
            | Self::InputRefused { at, .. }
            | Self::UnattachedSteer { at, .. }
            | Self::Notice { at, .. }
            | Self::ModelSwitch { at, .. }
            | Self::Handoff { at, .. }
            | Self::SegmentStarted { at, .. }
            | Self::SegmentEnded { at, .. }
            | Self::RoundStarted { at, .. }
            | Self::RoundEnded { at, .. } => *at,
        }
    }

    pub fn as_turn(&self) -> Option<&TranscriptTurn> {
        match self {
            Self::Turn(turn) => Some(turn),
            _ => None,
        }
    }

    pub fn as_turn_mut(&mut self) -> Option<&mut TranscriptTurn> {
        match self {
            Self::Turn(turn) => Some(turn),
            _ => None,
        }
    }
}

/// How an agent's process ended (`agent.exited`); either part is missing when the driver
/// cannot tell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExit {
    pub cause: Option<crossagents_core::ExitCause>,
    pub code: Option<i32>,
}

/// A single accepted input, independent of its execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageReceipt {
    /// Sequence number of the `agent.input` event that accepted this message.
    #[ts(type = "number")]
    pub accepted_seq: u64,
    pub accepted_at: DateTime<Utc>,
    /// Reference to the execution anchor once this message starts.
    #[ts(type = "number | null")]
    pub execution_seq: Option<u64>,
    pub message_id: MessageId,
    pub input: String,
    /// Who sent the message; `None` for a person.
    pub from: Option<MessageSource>,
    /// The message this one answers, the conversation it belongs to, and the start of the
    /// message it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_to: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_excerpt: Option<String>,
    /// Files sent with the message; their contents at
    /// `GET /v1/agents/{key}/attachments/{id}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crossagents_core::Attachment>>", optional)]
    pub attachments: Vec<crossagents_core::Attachment>,
    /// Notices that rode along with the message: in what the
    /// agent read, after `input`, but not part of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub notices: Vec<String>,
    /// Why the message waits, while it has not started: the `agent.input`'s
    /// `queued_reason`, kept so a reloaded transcript says the same thing the live events
    /// did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queued_reason: Option<QueuedReason>,
    /// Taken back before it started: the row stays where it was sent and says so
    /// (`agent.input_withdrawn`), instead of vanishing on a reload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub withdrawn: Option<bool>,
}

/// An execution anchored at the persisted turn start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TranscriptTurn {
    #[ts(type = "number")]
    pub seq: u64,
    pub message_id: MessageId,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    /// When the turn last produced output or tool activity (`agent.turn_started` initially,
    /// advanced on `agent.output` and `agent.tool_*`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_output_at: Option<DateTime<Utc>>,
    /// Set once the turn has ended.
    pub stop_reason: Option<StopReason>,
    /// In arrival order. Consecutive output of the same stream is merged into one item.
    pub items: Vec<TranscriptItem>,
    /// What the turn changed, file by file; the diff itself is at
    /// `GET /v1/agents/{key}/turns/{message_id}/diff`. Absent for turns that changed nothing
    /// (or whose changes no one could see).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diff: Option<TurnDiffStat>,
}

/// Files a turn changed, with added and removed lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnDiffStat {
    pub files: Vec<FileStat>,
    pub added: u32,
    pub removed: u32,
    pub source: DiffSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileStat {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

impl TurnDiffStat {
    /// Counts a unified diff (`git diff` output, one or more files). A bare hunk list without
    /// `diff --git` headers counts as one file named after its `+++`/`---` lines.
    pub fn from_diff(diff: &str, source: DiffSource) -> Self {
        let mut files: Vec<FileStat> = Vec::new();
        // In a file's header (before its first hunk), `---`/`+++` name files, not lines.
        let mut header = true;
        let new_file = |files: &mut Vec<FileStat>, path: String| {
            files.push(FileStat {
                path,
                added: 0,
                removed: 0,
            })
        };
        for line in diff.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                let path = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b).to_owned();
                new_file(&mut files, path);
                header = true;
                continue;
            }
            if header
                && let Some(path) = line
                    .strip_prefix("+++ ")
                    .map(|p| p.strip_prefix("b/").unwrap_or(p))
                    .or_else(|| {
                        line.strip_prefix("--- ")
                            .map(|p| p.strip_prefix("a/").unwrap_or(p))
                    })
            {
                let name = (path != "/dev/null").then(|| path.to_owned());
                if let Some(file) = files.last_mut() {
                    if file.path.is_empty()
                        && let Some(name) = name
                    {
                        file.path = name;
                    }
                } else {
                    new_file(&mut files, name.unwrap_or_default());
                }
                continue;
            }
            if line.starts_with("@@") {
                header = false;
                if files.is_empty() {
                    new_file(&mut files, String::new());
                }
                continue;
            }
            if header {
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if line.starts_with('+') {
                file.added += 1;
            } else if line.starts_with('-') {
                file.removed += 1;
            }
        }
        files.retain(|f| !f.path.is_empty() || f.added + f.removed > 0);
        Self {
            added: files.iter().map(|f| f.added).sum(),
            removed: files.iter().map(|f| f.removed).sum(),
            files,
            source,
        }
    }
}

/// `GET /v1/agents/{key}/turns/{message_id}/diff`: everything one turn changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnDiffResponse {
    pub message_id: MessageId,
    /// Unified diff.
    pub diff: String,
    pub stat: TurnDiffStat,
}

/// Identity of a tool detail request. Historical records lack a session instance.
/// The detail GET route requires `target=key&session_instance_id=…` or `target=legacy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ToolDetailTarget {
    Key {
        key: ToolCallKey,
    },
    Legacy {
        agent_id: AgentId,
        message_id: MessageId,
        tool_call_id: String,
    },
}

impl ToolDetailTarget {
    pub fn agent_id(&self) -> AgentId {
        match self {
            Self::Key { key } => key.agent_id,
            Self::Legacy { agent_id, .. } => *agent_id,
        }
    }

    pub fn message_id(&self) -> MessageId {
        match self {
            Self::Key { key } => key.message_id,
            Self::Legacy { message_id, .. } => *message_id,
        }
    }
}

/// `GET /v1/agents/{key}/turns/{message_id}/tools/{tool_call_id}`: full output & detail of a single tool call
/// fetched lazily after loading a `slim=true` transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolCallDetailResponse {
    pub message_id: crossagents_core::MessageId,
    pub tool_call_id: String,
    /// Absent for historical events that did not persist a canonical identity.
    pub key: Option<ToolCallKey>,
    pub lifecycle: ToolLifecycle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<Box<crossagents_core::ToolDetail>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptItem {
    Output {
        stream: OutputStream,
        text: String,
    },
    ToolCall {
        tool_call_id: String,
        title: String,
        kind: Option<String>,
        /// Absent for historical events that did not persist a canonical identity.
        key: Option<ToolCallKey>,
        lifecycle: ToolLifecycle,
        /// Live output while it runs (e.g. a command's stdout).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<String>,
        /// What it did, once the agent reports it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        detail: Option<Box<crossagents_core::ToolDetail>>,
        /// Present (`Some(true)`) on `slim=true` transcripts when heavy `output`/`detail` were
        /// omitted and can be loaded lazily via `GET /v1/agents/{key}/turns/{message_id}/tools/{tool_call_id}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        has_detail: Option<bool>,
    },
    /// Historical permission action without an authoritative decision or delivery receipt.
    Permission {
        kind: String,
        title: String,
        decision: crossagents_core::PermissionDecision,
    },
    /// A successful steer, acknowledging the original parent execution.
    Steer {
        message_id: crossagents_core::MessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<crossagents_core::Attachment>>", optional)]
        attachments: Vec<crossagents_core::Attachment>,
        parent_message_id: Option<MessageId>,
        from: Option<MessageSource>,
        #[ts(type = "number")]
        seq: u64,
        accepted_at: DateTime<Utc>,
        read_at: Option<DateTime<Utc>>,
    },
    /// Worth showing, but nothing failed.
    Warning {
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TranscriptUsage {
    /// Tokens in the context window.
    #[ts(type = "number")]
    pub used: u64,
    /// Size of the context window.
    #[ts(type = "number")]
    pub size: u64,
    pub cost_usd: Option<f64>,
    /// Cumulative token counts of the session, when the agent reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tokens: Option<crossagents_core::TokenUsage>,
    /// What fills the window, by kind, as of the agent's last turn (Claude Code only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parts: Option<Vec<crossagents_core::ContextPart>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_diff_handles_malformed_and_dev_null_headers_without_panicking() {
        let empty_header = TurnDiffStat::from_diff(
            "---\n+++\n--- \n+++ \n@@ -0,0 +1 @@\n+hello\n",
            DiffSource::Driver,
        );
        assert_eq!(empty_header.added, 1);
        assert_eq!(empty_header.removed, 0);
        assert_eq!(empty_header.files.len(), 1);
        assert_eq!(empty_header.files[0].path, "");

        let dev_null_only = TurnDiffStat::from_diff(
            "--- /dev/null\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n",
            DiffSource::Hub,
        );
        assert_eq!(dev_null_only.removed, 1);
        assert_eq!(dev_null_only.files.len(), 1);
        assert_eq!(dev_null_only.files[0].path, "");

        let bare_plus_only = TurnDiffStat::from_diff(
            "+++ b/src/lib.rs\n@@ -0,0 +1,2 @@\n+a\n+b\n",
            DiffSource::Driver,
        );
        assert_eq!(bare_plus_only.files.len(), 1);
        assert_eq!(bare_plus_only.files[0].path, "src/lib.rs");
        assert_eq!(bare_plus_only.added, 2);
    }

    #[test]
    fn from_diff_strips_exactly_one_side_prefix() {
        let path = |diff: &str| {
            TurnDiffStat::from_diff(diff, DiffSource::Hub).files[0]
                .path
                .clone()
        };
        assert_eq!(path("--- a/b/foo.rs\n@@ -1 +0,0 @@\n-x\n"), "b/foo.rs");
        assert_eq!(path("+++ b/a/foo.rs\n@@ -0,0 +1 @@\n+x\n"), "a/foo.rs");
        assert_eq!(path("+++ a/foo.rs\n@@ -0,0 +1 @@\n+x\n"), "a/foo.rs");
    }
}
