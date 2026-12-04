use std::num::NonZeroI32;

use serde::{Deserialize, Serialize};

use crate::driver::DriverKind;

/// The outcome of a tool observation or real execution. Evidence variants identify
/// their authority and reason together. Only an explicit, identity-matched fact from
/// the responsible boundary may establish a confirmed terminal outcome.
/// Display payloads (including text, titles, output, and detail) are not evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolOutcome {
    Succeeded { evidence: SuccessEvidence },
    Failed { evidence: FailureEvidence },
    Refused { evidence: RefusalEvidence },
    Cancelled { evidence: CancellationEvidence },
    Unknown { evidence: UnknownEvidence },
}

impl ToolOutcome {
    pub fn is_confirmed(self) -> bool {
        !matches!(self, Self::Unknown { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum SuccessEvidence {
    /// The protocol positively reports completion with success semantics.
    VendorCompleted { driver: DriverKind },
    /// A vendor's structured process result explicitly reports exit zero.
    VendorExitZero { driver: DriverKind },
    /// The MCP tool handler returned a successful result.
    McpResult,
    /// The local executor confirmed successful exit and any required tree cleanup.
    ExecutorExitZero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum FailureEvidence {
    VendorFailed {
        driver: DriverKind,
    },
    VendorMcpError {
        driver: DriverKind,
    },
    VendorExit {
        driver: DriverKind,
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        code: NonZeroI32,
    },
    McpResult {
        reason: McpFailureReason,
    },
    /// The sending boundary positively established that the request never left it.
    McpRequestNotSent {
        reason: McpTransportFailureReason,
    },
    Executor {
        reason: ExecutorFailureReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum McpFailureReason {
    InvalidRequest,
    UnknownTool,
    InvalidArguments,
    NotFound,
    Conflict,
    ToolFailed,
    AgentError,
    /// A confirmed failure from the handler; lost execution/response is Unknown.
    InternalError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum McpTransportFailureReason {
    ConnectionFailed,
    WriteRejected,
}

/// Reasons from the actual process supervisor, with explicit launch or exit evidence.
/// In particular, lock timeout is distinct from process exit 75, and every exited code
/// belongs to a process whose exit was observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ExecutorFailureReason {
    InvalidRequest,
    MissingProgram,
    LockTimeout,
    ResourceIo,
    Nesting,
    SpawnFailed,
    Exited {
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        code: NonZeroI32,
    },
    Signalled {
        signal: i32,
    },
    /// The running process timed out and its termination/cleanup was confirmed.
    RunTimeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum RefusalEvidence {
    /// The vendor explicitly reported refusal of this call.
    VendorDeclined { driver: DriverKind },
    /// Admission rejected an authenticated request before the tool could run.
    McpAdmissionDenied,
    /// The MCP tool's authoritative business result is a refusal.
    McpBusinessRefused,
    /// The executor positively established that permission prevented launch.
    ExecutorPermissionDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum CancellationEvidence {
    VendorCancelled {
        driver: DriverKind,
    },
    /// The MCP execution owner confirmed cancellation.
    McpExecutionCancelled,
    /// The executor confirmed cancellation and required process cleanup.
    ExecutorCancelled,
}

/// An observed end or loss of observation with no reliable execution outcome. A caller
/// disconnect, turn end, missing status, or inability to parse a response cannot prove
/// refusal, failure, cancellation or success of an underlying action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum UnknownEvidence {
    VendorMissingOutcome { driver: DriverKind },
    VendorUnrecognizedOutcome { driver: DriverKind },
    TurnEndedWithoutCompletion,
    SessionEndedWithoutCompletion,
    EventStreamLost,
    HubRestart,
    McpTransportLost,
    McpMalformedResponse,
    McpExecutionLost,
    McpOutcomeUnconfirmed,
    ExecutorLaunchUnconfirmed,
    ExecutorWaitFailed,
    ExecutorCleanupUnconfirmed,
    LegacyMissingEvidence,
}
