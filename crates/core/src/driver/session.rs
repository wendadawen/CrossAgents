use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::{
    AgentCommand, Capabilities, ContextPart, DriverKind, ExitCause, OutputStream,
    PermissionDecision, PermissionRequest, RateLimits, SessionSpec, StopReason, TokenUsage,
    ToolDetail, TurnOutcome,
};
use crate::attachment::AttachmentSupport;
use crate::error::CoreError;
use crate::tool_lifecycle::{
    ApprovalDelivery, ApprovalRequestId, ApprovalResolution, ToolLifecycle,
};

/// Something that happened inside a session, in the hub's own terms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEvent {
    pub kind: SessionEventKind,
    /// The vendor message this was translated from, for consumers that want detail the
    /// unified model leaves out. Never interpreted by the hub.
    pub raw: Option<serde_json::Value>,
}

impl SessionEvent {
    pub fn with_raw(kind: SessionEventKind, raw: serde_json::Value) -> Self {
        Self {
            kind,
            raw: Some(raw),
        }
    }
}

impl From<SessionEventKind> for SessionEvent {
    fn from(kind: SessionEventKind) -> Self {
        Self { kind, raw: None }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum SessionEventKind {
    /// The vendor's id for this session: an ACP session id, a Codex thread id. Joins
    /// CrossAgents sessions to vendor usage logs, and is what [`Driver::resume`] takes.
    Started {
        session_id: String,
    },
    /// An actual tool-protocol session distinct from the public resume handle.
    /// An image-only ACP connection belongs exclusively to its enclosing Hub prompt.
    ToolScopeStarted {
        session_id: String,
        turn_scoped: bool,
    },
    TurnStarted {
        turn_id: Option<String>,
    },
    Output {
        stream: OutputStream,
        text: String,
    },
    ToolObserved {
        observation: DriverToolObservation,
    },
    /// Delivery of an approval answer, independently of the approval owner's decision.
    ApprovalDelivered {
        approval_id: ApprovalRequestId,
        request_id: String,
        session_id: Option<String>,
        turn: DriverTurnRef,
        call_id: Option<String>,
        delivery: ApprovalDelivery,
    },
    /// Everything the turn changed so far, as a unified diff. Each event replaces the
    /// previous one for the same turn.
    TurnDiff {
        turn_id: Option<String>,
        diff: String,
    },
    /// The CLI reported the context window of `model` (a `modelUsage` key). Internal to the
    /// hub, which remembers it per account; never shown.
    ContextWindow {
        model: String,
        size: u64,
    },
    Usage {
        /// Context tokens in use and the window size (0 when unknown).
        used: u64,
        size: u64,
        cost_usd: Option<f64>,
        /// Cumulative counts, when the agent reports them.
        tokens: Option<TokenUsage>,
    },
    RateLimits {
        limits: RateLimits,
    },
    /// What fills the context window, by kind, when the agent can tell.
    ContextBreakdown {
        parts: Vec<ContextPart>,
    },
    /// The agent asked before acting; `decision` is the policy or handler decision
    /// before the driver maps it into the vendor protocol. Delivery is a separate fact.
    PermissionRequested {
        approval_id: ApprovalRequestId,
        request: PermissionRequest,
        session_id: Option<String>,
        turn: DriverTurnRef,
        call_id: Option<String>,
        decision: PermissionDecision,
        resolution: ApprovalResolution,
    },
    TurnCompleted {
        turn_id: Option<String>,
        stop_reason: StopReason,
    },
    /// The model has read a message put into the running turn with
    /// [`DriverSession::steer`].
    SteerRead {
        message_id: crate::MessageId,
    },
    /// The agent compacted its own context (Claude Code's `compact_boundary`, Codex's
    /// `contextCompaction`): what was in the context before is no longer there. The hub
    /// resets what it keeps per context on this (the stream rules). A compaction the hub
    /// asked for ([`DriverSession::compact`]) resets it itself; a driver that reports that
    /// one too only repeats a harmless reset.
    Compacted,
    /// The prompt of a turn was written to a file for the agent to read, because it could not
    /// go on the command line (`argv::prompt_via_file`). Sent once per such turn, before the
    /// CLI starts.
    PromptViaFile,
    /// A non-fatal problem worth surfacing (e.g. the requested model was not found).
    Warning {
        message: String,
    },
    /// The turn or session failed; the session may still take new turns.
    Error {
        message: String,
    },
    /// The agent process ended. The session is gone (until resumed, if it can be).
    Exited {
        message: String,
        /// How it ended, when the driver knows.
        cause: Option<ExitCause>,
        code: Option<i32>,
    },
}

/// The vendor's correlation for a tool observation. Missing or unmatched
/// identity must remain orphaned; the hub owns the canonical call key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DriverToolIdentity {
    pub session_id: Option<String>,
    pub turn: DriverTurnRef,
    pub request_id: Option<String>,
    pub call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DriverTurnRef {
    Vendor {
        turn_id: String,
    },
    /// The protocol has one in-flight prompt and only delivers events for it.
    SerialPrompt,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriverToolObservation {
    pub identity: DriverToolIdentity,
    pub event: DriverToolEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DriverToolEvent {
    Started {
        title: String,
        kind: Option<String>,
        lifecycle: ToolLifecycle,
    },
    /// Updates without a matching start are orphan observations.
    Updated {
        title: Option<String>,
        lifecycle: Option<ToolLifecycle>,
    },
    OutputDelta {
        text: String,
    },
    /// A vendor snapshot of the fields provided, including any cumulative output.
    DetailSnapshot {
        detail: ToolDetail,
    },
}

impl DriverToolIdentity {
    pub fn observe(&self, event: DriverToolEvent) -> SessionEventKind {
        SessionEventKind::ToolObserved {
            observation: DriverToolObservation {
                identity: self.clone(),
                event,
            },
        }
    }
}

/// A live session. Turns run one at a time: callers wait for `prompt` to return before
/// sending the next one.
#[async_trait]
pub trait DriverSession: Send + Sync {
    /// The vendor's session id (see [`SessionEventKind::Started`]).
    fn session_id(&self) -> &str;

    /// Runs one turn to completion. Output arrives as [`SessionEvent`]s meanwhile.
    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError>;

    /// Like [`Self::prompt`], with the message's files. Drivers that cannot pass files on
    /// natively get them written into the text (inline or by path), never dropped.
    async fn prompt_with(&self, prompt: &crate::Prompt) -> Result<TurnOutcome, CoreError> {
        if prompt.attachments.is_empty() {
            self.prompt(&prompt.text).await
        } else {
            self.prompt(&prompt.with_references()).await
        }
    }

    /// What this session's agent takes as files, when it declared it at start (ACP agents
    /// do). `None`: whatever its driver's [`Capabilities::attachments`] says.
    fn attachment_support(&self) -> Option<AttachmentSupport> {
        None
    }

    /// The slash commands and skills the agent's own CLI reports for this session (Claude
    /// Code's `system/init`), names without the leading `/`. `None` when the driver does not
    /// report them, or the session has not said yet.
    fn commands(&self) -> Option<Vec<AgentCommand>> {
        None
    }

    /// Hands a message to the running turn, without starting a new one. Fails when the
    /// driver cannot, or no turn runs: the hub then queues the message. The driver reports
    /// [`SessionEventKind::SteerRead`] once the model has read it.
    /// The caller binds this request to its current prompt and must not start another
    /// prompt on this session until the request settles. A conflict means the intended
    /// turn can no longer accept the message; ambiguous delivery is `OutcomeUnknown`.
    async fn steer(
        &self,
        _message_id: crate::MessageId,
        _prompt: &crate::Prompt,
    ) -> Result<(), CoreError> {
        Err(unsupported("steer"))
    }

    /// Stops the running turn; `prompt` then returns [`StopReason::Cancelled`]. Does
    /// nothing when no turn runs.
    async fn interrupt(&self) -> Result<(), CoreError>;

    /// Releases the session's resources while keeping it resumable with
    /// [`Driver::resume`]. Fails while a turn runs.
    async fn suspend(&self) -> Result<(), CoreError> {
        Err(unsupported("suspend"))
    }

    /// A new session with this one's history up to and including `at_turn` (all of it
    /// when `None`). `spec` describes the new session (name, directory, events).
    async fn fork(
        &self,
        _at_turn: Option<&str>,
        _spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        Err(unsupported("fork"))
    }

    /// Drops `before_turn` and every later turn from the history. With `revert_files`,
    /// also undoes the files they changed (needs [`Capabilities::revert_files`]).
    async fn rollback(&self, _before_turn: &str, _revert_files: bool) -> Result<(), CoreError> {
        Err(unsupported("rollback"))
    }

    /// Model and reasoning effort for the following turns; `None` keeps the current one.
    async fn set_model(
        &self,
        _model: Option<&str>,
        _effort: Option<&str>,
    ) -> Result<(), CoreError> {
        Err(unsupported("set_model"))
    }

    /// The speed tier for the following turns (a [`crate::ModelSpeed::id`]); `None` is the
    /// standard speed. Only a driver whose CLI has speed tiers takes it.
    async fn set_speed(&self, _speed: Option<&str>) -> Result<(), CoreError> {
        Err(unsupported("set_speed"))
    }

    /// Summarizes the history to free context.
    async fn compact(&self) -> Result<(), CoreError> {
        Err(unsupported("compact"))
    }

    /// Ends the session for good, stopping a running turn first.
    async fn shutdown(&self);

    /// The process runs in a runtime host and survives the hub: when the hub leaves, the
    /// session is left running for the next hub to [`Driver::adopt`].
    fn outlives_hub(&self) -> bool {
        false
    }

    /// For a session from [`Driver::adopt`] with `turn_running`: waits for the turn the
    /// previous hub started. `None` when there is no such turn.
    async fn adopted_turn(&self) -> Option<Result<TurnOutcome, CoreError>> {
        None
    }
}

/// One Profile's way of running sessions.
#[async_trait]
pub trait Driver: Send + Sync {
    /// The Profile's name, e.g. `codex`.
    fn name(&self) -> &str;
    fn kind(&self) -> DriverKind;
    fn capabilities(&self) -> Capabilities;
    /// Models this Profile knows about, for display and validation hints.
    fn models(&self) -> Vec<String>;
    /// The reasoning effort levels `model` takes, lowest first, when the CLI reports them per
    /// model (`with-cli model list` does); `Some` with no levels for a model that takes none.
    /// `None` when the CLI does not say, and the profile's own `efforts` then apply. Asking
    /// for a level a model does not take fails the turn, so a picker offers only these.
    fn model_efforts(&self, _model: &str) -> Option<Vec<String>> {
        None
    }
    /// Whether the program it launches can be found on this machine. A Profile that is not
    /// installed offers no models, so nothing is started on it only to fail.
    fn installed(&self) -> bool {
        true
    }
    /// Where that program was found, and how to install it when it was not: what
    /// `PluginInfo::cli` reports. `None` for drivers that launch
    /// whatever they are configured with (ACP).
    async fn cli_status(&self) -> Option<crate::CliStatus> {
        None
    }
    /// Asks the program its version, so that a later [`Self::cli_status`] can report it.
    /// The hub runs this in the background at startup, never on a request's path: the answer
    /// costs a subprocess, and `GET /v1/plugins` must not wait for one.
    async fn probe_cli(&self) {}
    /// Forgets what the last lookup and the version probe remembered, so that the next
    /// [`Self::cli_status`] looks again: called after an install or an upgrade, which may
    /// have put a new file where the old one was.
    fn refresh_cli(&self) {}
    /// Everywhere the description looks for its CLI on this machine, for a failure report
    /// ("the command succeeded, but nothing was found: it looked in ...").
    fn cli_places(&self) -> Vec<String> {
        Vec::new()
    }
    /// Opens a new session.
    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError>;
    /// Reopens a suspended session by the id it reported in
    /// [`SessionEventKind::Started`].
    async fn resume(
        &self,
        _session_id: &str,
        _spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        Err(unsupported("resume"))
    }
    /// Takes over the session's process left running by a previous hub (it runs in a
    /// runtime host, see [`DriverSession::outlives_hub`]). `turn_running`: the previous hub
    /// saw a turn start and not end; [`DriverSession::adopted_turn`] then waits for it.
    /// `Ok(None)` when no such process is left.
    async fn adopt(
        &self,
        _session_id: &str,
        _turn_running: bool,
        _spec: SessionSpec,
    ) -> Result<Option<Box<dyn DriverSession>>, CoreError> {
        Ok(None)
    }
}

fn unsupported(what: &str) -> CoreError {
    CoreError::Unsupported(format!("{what} is not supported by this driver"))
}
