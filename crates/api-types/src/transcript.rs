use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crossagents_core::{
    Agent, Capabilities, DeliveryStatus, DiffSource, DriverKind, MessageId, MessageSource,
    OutputStream, QueuedReason, StopReason, ToolStatus,
};

/// A session's conversation, rebuilt from its events and grouped by turn.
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
    /// `state != idle` and "next" as `queued`, instead of working either out itself
    #[serde(default)]
    pub delivery: DeliveryStatus,
    /// Oldest first. A message still waiting for its turn is the last turn, not started.
    pub turns: Vec<TranscriptTurn>,
    /// Latest context usage the agent reported.
    pub usage: Option<TranscriptUsage>,
    /// Each switch of model or reasoning effort, oldest first; clients show them between the
    /// turns by time.
    #[serde(default)]
    pub switches: Vec<ModelSwitch>,
    /// What the conversation has spent: this agent and every teammate on its team, as far
    /// as they report cost. `None` when none of them reports any.
    #[serde(default)]
    #[ts(optional)]
    pub conversation_cost_usd: Option<f64>,
    /// The work group this conversation leads (its team lives there: `PUT /v1/works/{id}/team`
    /// changes it); `None` until it has one, which its first recruit gives it.
    #[serde(default)]
    #[ts(optional)]
    pub work_id: Option<crossagents_core::WorkId>,
    /// The group's team, in order; empty without a group.
    #[serde(default)]
    pub team: Vec<crossagents_core::AgentId>,
    /// Why the agent is in error (its latest `agent.error`), while it is; also when it failed
    /// before any turn, e.g. because its CLI could not be started.
    #[serde(default)]
    #[ts(optional)]
    pub error: Option<String>,
    /// How its process ended, when that is the `error` (its `agent.exited`).
    #[serde(default)]
    #[ts(optional)]
    pub exit: Option<AgentExit>,
    /// The last event folded in; follow `GET /v1/events?agent=…&since=<last_seq>` from here.
    #[ts(type = "number")]
    pub last_seq: u64,
    /// Total turns in the full conversation (populated when `limit` / `before` / `slim` is used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub total_turns: Option<usize>,
    /// True when older turns exist before `turns[0]` (populated on paginated queries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_more: Option<bool>,
}

/// How an agent's process ended (`agent.exited`); either part is missing when the driver
/// cannot tell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExit {
    pub cause: Option<crossagents_core::ExitCause>,
    pub code: Option<i32>,
}

/// The model or reasoning effort an agent runs on was switched (`agent.model_changed`);
/// `None` is the plugin's or model's default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModelSwitch {
    pub at: DateTime<Utc>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub from_model: Option<String>,
    pub from_effort: Option<String>,
}

/// One message to the session and everything the agent did in answer to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TranscriptTurn {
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
    pub sent_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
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
            if header && (line.starts_with("+++ ") || line.starts_with("--- ")) {
                let path = line[4..].trim_start_matches("a/").trim_start_matches("b/");
                if files.is_empty() {
                    new_file(&mut files, String::new());
                }
                let file = files.last_mut().expect("just pushed");
                if file.path.is_empty() && path != "/dev/null" {
                    file.path = path.to_owned();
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

/// `GET /v1/agents/{key}/tools/{tool_call_id}`: full output & detail of a single tool call
/// fetched lazily after loading a `slim=true` transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolCallDetailResponse {
    pub tool_call_id: String,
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
        status: ToolStatus,
        /// Live output while it runs (e.g. a command's stdout).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<String>,
        /// What it did, once the agent reports it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        detail: Option<Box<crossagents_core::ToolDetail>>,
        /// Present (`Some(true)`) on `slim=true` transcripts when heavy `output`/`detail` were
        /// omitted and can be loaded lazily via `GET /v1/agents/{key}/tools/{tool_call_id}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        has_detail: Option<bool>,
    },
    /// Asked before acting; `decision` is what the permission policy answered.
    Permission {
        kind: String,
        title: String,
        decision: crossagents_core::PermissionDecision,
    },
    /// A message put into this turn while it ran. `read` once the model has seen it.
    Steer {
        message_id: crossagents_core::MessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<crossagents_core::Attachment>>", optional)]
        attachments: Vec<crossagents_core::Attachment>,
        read: bool,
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
