//! Drivers: how the hub talks to agents.
//!
//! A [`Driver`] runs one Profile's sessions through one vendor interface (Codex
//! app-server, an ACP agent, ...). It reports what it can do in [`Capabilities`] and
//! translates the vendor's events into [`SessionEvent`]s; nothing above this layer sees a
//! vendor protocol. Callers check capabilities before using optional operations; a driver
//! answers an operation it lacks with [`CoreError::Unsupported`] rather than faking it.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::account::{Credits, LimitGroup, RateWindow, ResetCredit};
use crate::attachment::AttachmentSupport;
use crate::error::CoreError;
use crate::model::Agent;
use crate::tool_lifecycle::{
    ApprovalCancellationReason, ApprovalDenialReason, ApprovalGrantReason, ApprovalRequestId,
    ApprovalResolution, ApprovalScope, ApprovalUnknownReason, SessionInstanceId,
};

pub mod host_delivery;
mod session;

pub use session::{
    Driver, DriverSession, DriverToolEvent, DriverToolIdentity, DriverToolObservation,
    DriverTurnRef, SessionEvent, SessionEventKind,
};

/// Which driver runs a Profile (`driver = "..."` in its configuration).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum DriverKind {
    /// `codex app-server`: one process per Profile, one thread per session.
    CodexNative,
    /// `claude -p` with its stream-json control protocol: one process per session.
    ClaudeNative,
    /// WorkBuddy's CodeBuddy CLI, which speaks the same stream-json control protocol as
    /// Claude Code: one process per session.
    CodebuddyNative,
    /// Cursor's `agent -p`: one process per turn, with a persistent chat id.
    CursorNative,
    /// Google Antigravity CLI's `agy --input-format stream-json --output-format
    /// stream-json`: one process per session, resumed by its conversation id.
    AntigravityNative,
    /// Any ACP agent; the fallback for everything else. The default.
    #[default]
    AcpGeneric,
}

impl DriverKind {
    pub const ALL: [DriverKind; 6] = [
        Self::CodexNative,
        Self::ClaudeNative,
        Self::CodebuddyNative,
        Self::CursorNative,
        Self::AntigravityNative,
        Self::AcpGeneric,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodexNative => "codex-native",
            Self::ClaudeNative => "claude-native",
            Self::CodebuddyNative => "codebuddy-native",
            Self::CursorNative => "cursor-native",
            Self::AntigravityNative => "antigravity-native",
            Self::AcpGeneric => "acp-generic",
        }
    }
}

impl fmt::Display for DriverKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DriverKind {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| {
                CoreError::Unsupported(format!(
                    "driver {s:?} (known: codex-native, claude-native, codebuddy-native, cursor-native, antigravity-native, acp-generic)"
                ))
            })
    }
}

/// What a driver can do. Clients show an operation only when its
/// flag is set; a missing capability degrades the feature instead of failing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Capabilities {
    /// Output arrives while the turn runs.
    pub streaming: bool,
    /// [`DriverSession::interrupt`] stops a running turn.
    pub interrupt: bool,
    /// [`DriverSession::steer`] gives a running turn another message.
    #[serde(default)]
    pub steer: bool,
    /// Collaboration tools can be mounted as MCP servers.
    pub mcp: bool,
    /// One agent process serves several sessions.
    pub multi_session: bool,
    /// [`DriverSession::suspend`] and [`Driver::resume`]: the session outlives its process.
    pub resume: bool,
    /// A suspended session resumes in another working directory with its conversation:
    /// the hub can move the agent into a task's worktree and back.
    pub move_cwd: bool,
    /// [`DriverSession::fork`].
    pub fork: bool,
    /// [`DriverSession::rollback`] of the conversation history.
    pub rollback: bool,
    /// `rollback` can also undo the files those turns changed.
    pub revert_files: bool,
    /// [`DriverSession::set_model`] between turns (model and reasoning effort).
    pub set_model: bool,
    /// [`SessionEventKind::TurnDiff`]: the files a turn changed, as a diff.
    pub structured_diff: bool,
    /// [`SessionEventKind::Usage`].
    pub usage: bool,
    /// [`SessionEventKind::RateLimits`].
    pub rate_limits: bool,
    /// Permission requests go through [`SessionSpec::permissions`] when one is given.
    pub permission_callback: bool,
    /// [`DriverSession::compact`].
    pub compaction: bool,
    /// Which kinds of file the agent takes with a message. `None` while
    /// it has not said: ACP agents declare this when their session starts, so a client
    /// allows the entries it knows nothing about and lets the hub decide.
    pub attachments: Option<AttachmentSupport>,
}

/// How to answer permission requests when no [`PermissionHandler`] is given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PermissionPolicy {
    /// Approve everything; isolation comes from the workspace.
    #[default]
    Bypass,
    /// Reject everything that asks.
    Deny,
    /// Ask about everything, and let a [`PermissionHandler`] pass what is safe and put the
    /// dangerous to the person. Without a handler: allow.
    Guard,
}

impl PermissionPolicy {
    /// The explicitly configured override, before applying a run policy or a vendor default.
    pub fn configured(agent: &Agent) -> Option<Self> {
        agent.config.get("permission").and_then(|value| serde_json::from_value(value.clone()).ok())
    }

    pub fn decide(self) -> PermissionDecision {
        match self {
            Self::Bypass | Self::Guard => PermissionDecision::Allow,
            Self::Deny => PermissionDecision::Deny,
        }
    }
}

/// The person's persistent choice for the workers of a work group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TeamPermission {
    Default,
    Guard,
    Deny,
    Bypass,
}

impl From<Option<PermissionPolicy>> for TeamPermission {
    fn from(permission: Option<PermissionPolicy>) -> Self {
        match permission {
            None => Self::Default,
            Some(PermissionPolicy::Guard) => Self::Guard,
            Some(PermissionPolicy::Deny) => Self::Deny,
            Some(PermissionPolicy::Bypass) => Self::Bypass,
        }
    }
}

impl TeamPermission {
    /// Project the selected policy into the agent snapshot consumed by drivers.
    /// An explicit default removes the override and follows the round's policy.
    pub fn apply(self, agent: &mut Agent) {
        if !agent.config.is_object() {
            agent.config = serde_json::json!({});
        }
        if let Some(config) = agent.config.as_object_mut() {
            match self.override_policy() {
                None => {
                    config.remove("permission");
                }
                Some(permission) => {
                    config.insert("permission".into(), serde_json::json!(permission));
                }
            }
        }
    }

    fn override_policy(self) -> Option<PermissionPolicy> {
        match self {
            Self::Default => None,
            Self::Guard => Some(PermissionPolicy::Guard),
            Self::Deny => Some(PermissionPolicy::Deny),
            Self::Bypass => Some(PermissionPolicy::Bypass),
        }
    }
}

/// The permission a live worker process actually received. It is a runtime receipt,
/// independent of the user's current choice, for safe recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSessionPermission {
    pub configured: Option<PermissionPolicy>,
    pub effective: PermissionPolicy,
}

/// The complete command supplied by the permission protocol, with its argument
/// boundaries intact when the protocol supplies an argv.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandInvocation {
    Argv(Vec<String>),
    Shell(String),
}

/// An agent asking before it acts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// The vendor's id for the request.
    pub id: String,
    pub turn_id: Option<String>,
    /// `command`, `file_change`, `permissions`, `mcp_elicitation`, or the vendor's word.
    pub kind: String,
    /// For display; may be a vendor summary.
    pub title: String,
    /// Absent when only a summary or opaque vendor input is available.
    pub command: Option<CommandInvocation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    Allow,
    /// Allow, and do not ask again for the same thing in this session.
    AllowForSession,
    Deny,
    /// Deny and stop the turn.
    Cancel,
}

/// The owner's permission answer, independent of how the driver encodes or
/// delivers it over the vendor protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionAnswer {
    pub decision: PermissionDecision,
    pub resolution: ApprovalResolution,
}

impl PermissionAnswer {
    pub fn policy(decision: PermissionDecision) -> Self {
        let resolution = match decision {
            PermissionDecision::Allow => ApprovalResolution::Allowed {
                reason: ApprovalGrantReason::Policy,
                scope: ApprovalScope::Once,
            },
            PermissionDecision::AllowForSession => ApprovalResolution::Allowed {
                reason: ApprovalGrantReason::Policy,
                scope: ApprovalScope::Session,
            },
            PermissionDecision::Deny => ApprovalResolution::Denied {
                reason: ApprovalDenialReason::Policy,
            },
            PermissionDecision::Cancel => ApprovalResolution::Cancelled {
                reason: ApprovalCancellationReason::Vendor,
            },
        };
        Self {
            decision,
            resolution,
        }
    }
}

/// Decides permission requests on the hub's behalf (rules, the Planner, a human).
#[async_trait]
pub trait PermissionHandler: Send + Sync {
    async fn decide(&self, request: &PermissionRequest) -> PermissionDecision;

    /// A session owns its own approval request identities. Driver adapters mint
    /// the request id once and retain it for resolution and response delivery.
    async fn decide_with_receipt(
        &self,
        _request_id: ApprovalRequestId,
        request: &PermissionRequest,
    ) -> PermissionAnswer {
        PermissionAnswer {
            decision: self.decide(request).await,
            resolution: ApprovalResolution::Unknown {
                reason: ApprovalUnknownReason::ResolutionLost,
            },
        }
    }

    /// Bind a callback to the Hub's actual session, before any driver request
    /// can reach it. Handlers outside the Hub need no session binding.
    fn bind_approval_session(&self, _instance: SessionInstanceId) {}

    /// Settle pending callbacks when their session is cancelled or disconnected.
    async fn cancel_approvals(&self, _reason: ApprovalCancellationReason) {}
}

/// An MCP server to mount into the session (stdio transport).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Everything a driver needs to open, resume or fork a session.
pub struct SessionSpec {
    /// The session's record: model, working directory, driver settings in `config`.
    pub agent: Agent,
    pub mcp_servers: Vec<McpServerSpec>,
    pub permission: PermissionPolicy,
    /// Asked about permission requests instead of `permission`, by drivers with
    /// `permission_callback`.
    pub permissions: Option<Arc<dyn PermissionHandler>>,
    /// Launch command override (`[plugins.<name>] command` or the agent's `config.command`).
    pub command: Option<Vec<String>>,
    /// Opening instructions: who the session is and how it works with others.
    pub instructions: Option<String>,
    /// Extra environment for the agent process (e.g. the bound account's `CODEX_HOME`).
    pub env: Vec<(String, String)>,
    /// Where the session reports what happens.
    pub events: mpsc::UnboundedSender<SessionEvent>,
    /// Context windows this session's account reported before, by model name (the CLI's own
    /// id and the name the hub launched with). Empty when unknown.
    pub context_windows: HashMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    Text,
    Thought,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    /// The turn failed (the agent reported an error, or its process died).
    Error,
    /// The turn's outcome is unknown: its process went away with the hub that ran it (a hub
    /// restart that could not take the process over). Never retried by itself.
    Interrupted,
}

/// Why an agent process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ExitCause {
    /// It exited by itself with code 0 (e.g. its input was closed).
    Exited,
    /// It exited by itself with another code.
    Crashed,
    /// CrossAgents stopped it (stop, archive, a failed start).
    Killed,
    /// Its runtime host went away without saying how it ended (killed from outside, say).
    Lost,
}

impl ExitCause {
    /// `"exited"`, `"crashed (exit code 3)"`, ...: for messages.
    pub fn describe(self, code: Option<i32>) -> String {
        let word = match self {
            Self::Exited => "exited",
            Self::Crashed => "crashed",
            Self::Killed => "was stopped",
            Self::Lost => "was lost",
        };
        match code {
            Some(code) if self != Self::Killed => format!("{word} (exit code {code})"),
            _ => word.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcome {
    pub stop_reason: StopReason,
    /// The vendor's id for the turn, for [`DriverSession::fork`] and
    /// [`DriverSession::rollback`]. `None` when the driver has no turn ids.
    pub turn_id: Option<String>,
}

/// One share of the context window, as the agent accounts for it (Claude Code's `/context`):
/// the system prompt, tools, MCP tools, skills, messages, the buffer kept for compaction,
/// free space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ContextPart {
    /// Stable key (`system_prompt`, `messages`, `free_space`…).
    pub id: String,
    /// As the agent names it.
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tokens: u64,
    /// `used` (in the window), `deferred` (loaded only when needed), `buffer` (kept free
    /// for compaction) or `free`.
    pub kind: String,
}

/// Something the agent's own CLI brings besides its tools: a slash command, or a skill.
/// What a GUI offers when the session's driver reports them (`system/init` in Claude Code's
/// stream-json).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AgentCommand {
    /// As the CLI names it, without the leading `/`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub description: Option<String>,
    pub kind: AgentCommandKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandKind {
    /// A slash command (`/compact`, `/review`).
    Command,
    /// A skill the CLI can load.
    Skill,
}

/// Cumulative token counts of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TokenUsage {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub input: u64,
    /// Part of `input` served from the prompt cache.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cached_input: u64,
    /// Part of `input` written to the prompt cache.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cache_write_input: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub output: u64,
    /// Part of `output` spent on reasoning.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub reasoning_output: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: u64,
    /// Cumulative model requests, if known.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub requests: Option<u64>,
}

/// What a tool call did, as far as the agent tells: the command and its result, the files
/// it changed, or an MCP call's arguments and result. Fields the agent does not report
/// stay empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ToolDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional, type = "number"))]
    pub duration_ms: Option<u64>,
    /// The command's output (the tail, if it was long).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub output: Option<String>,
    #[serde(default)]
    pub changes: Vec<FileChange>,
    /// Arguments and result of an MCP or other tool call, as JSON text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub error: Option<String>,
}

/// One file a tool call changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FileChange {
    pub path: String,
    /// `add`, `delete`, `update` or the vendor's word.
    pub kind: String,
    /// Unified diff of the change; empty when unknown.
    pub diff: String,
}

/// The account's quota as the agent last saw it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RateLimits {
    pub windows: Vec<RateWindow>,
    pub credits: Option<Credits>,
    pub plan: Option<String>,
    /// Why the account is blocked, if it is (vendor wording).
    pub reached: Option<String>,
    /// The separate limits this report covers (a full read lists every one; a per-call
    /// update only the one in use).
    #[serde(default)]
    pub by_limit: Vec<LimitGroup>,
    /// Reset credits, when the report includes them (full reads do).
    #[serde(default)]
    pub reset_credits: Option<Vec<ResetCredit>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_token_usage_defaults_new_fields() {
        let usage: TokenUsage = serde_json::from_str(
            r#"{"input":10,"cached_input":2,"output":3,"reasoning_output":1,"total":13}"#,
        )
        .unwrap();
        assert_eq!(usage.cache_write_input, 0);
        assert_eq!(usage.requests, None);
    }

    #[test]
    fn driver_kinds_round_trip() {
        for kind in DriverKind::ALL {
            assert_eq!(kind.as_str().parse::<DriverKind>().unwrap(), kind);
            let json = serde_json::to_value(kind).unwrap();
            assert_eq!(json, kind.as_str());
            assert_eq!(serde_json::from_value::<DriverKind>(json).unwrap(), kind);
        }
        assert_eq!(DriverKind::default(), DriverKind::AcpGeneric);
        assert!("codex".parse::<DriverKind>().is_err());
    }
}
