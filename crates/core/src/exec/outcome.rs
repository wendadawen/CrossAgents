//! Execution facts from the local executor. Receipts contain no command, environment, output,
//! or authorization. A receipt's ID identifies only this execution.

use std::process::ExitStatus;

use serde::{Deserialize, Serialize};

use super::ExecError;
use crate::process::{SpawnEvidence, SpawnFailure, SpawnStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ExecutionPhase {
    Resolve,
    Acquire,
    Spawn,
    Running,
    Drain,
    /// Historical evidence cannot establish the phase.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NotStartedReason {
    InvalidRequest,
    ResolutionFailure,
    /// The OS reported a missing path for launching the program (which can also be
    /// its interpreter or working directory). No command exit was observed.
    MissingProgram,
    LockTimeout,
    Cancelled,
    ResourceIo,
    Nesting,
    SpawnFailure,
    SupervisionFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    SpawnSupervision,
    PublishFailure,
    WaitFailure,
    OutputFailure,
    ExitStatusUnknown,
    TreeFailure,
    EvidenceUnavailable,
}

/// The actual root status, independent of why waiting ended or how the tree was collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RootExit {
    Exited { code: i32 },
    Signalled { signal: i32 },
    Unknown,
}

impl From<ExitStatus> for RootExit {
    fn from(status: ExitStatus) -> Self {
        if let Some(code) = status.code() {
            return Self::Exited { code };
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                return Self::Signalled { signal };
            }
        }
        Self::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TreeDisposition {
    Empty,
    Terminated,
    /// The enclosing executor owns supervision. This invocation cannot certify convergence.
    Inherited,
    Unknown,
}

/// Why execution ended. A controlled timeout/cancellation can have a real root status, too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Completion {
    Finished,
    Cancelled {
        phase: ExecutionPhase,
    },
    TimedOut {
        phase: ExecutionPhase,
    },
    Unknown {
        phase: ExecutionPhase,
        reason: UnknownReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionOutcome {
    NotStarted {
        phase: ExecutionPhase,
        reason: NotStartedReason,
    },
    /// The command was observed to start, even if its PID or exit could not be obtained.
    Started {
        pid: Option<u32>,
        root: RootExit,
        tree: TreeDisposition,
        completion: Completion,
    },
    /// There is insufficient evidence for either a start or a refusal to start.
    Unknown {
        phase: ExecutionPhase,
        reason: UnknownReason,
        pid: Option<u32>,
    },
}

impl Default for ExecutionOutcome {
    fn default() -> Self {
        Self::Unknown {
            phase: ExecutionPhase::Unknown,
            reason: UnknownReason::EvidenceUnavailable,
            pid: None,
        }
    }
}

impl ExecutionOutcome {
    pub fn not_started(phase: ExecutionPhase, reason: NotStartedReason) -> Self {
        Self::NotStarted { phase, reason }
    }

    pub fn from_acquire_error(error: &ExecError) -> Self {
        let reason = match error {
            ExecError::Timeout { .. } => NotStartedReason::LockTimeout,
            ExecError::Nesting(_) => NotStartedReason::Nesting,
            ExecError::Io(_) | ExecError::Json(_) => NotStartedReason::ResourceIo,
        };
        Self::not_started(ExecutionPhase::Acquire, reason)
    }

    pub fn from_spawn_failure(failure: &SpawnFailure) -> Self {
        let phase = ExecutionPhase::Spawn;
        let reason = match failure.stage {
            SpawnStage::Publish => UnknownReason::PublishFailure,
            _ => UnknownReason::SpawnSupervision,
        };
        match failure.evidence {
            SpawnEvidence::NotStarted => Self::not_started(
                phase,
                match failure.stage {
                    SpawnStage::Prepare => NotStartedReason::ResourceIo,
                    SpawnStage::Spawn if failure.error.kind() == std::io::ErrorKind::NotFound => {
                        NotStartedReason::MissingProgram
                    }
                    SpawnStage::Spawn => NotStartedReason::SpawnFailure,
                    SpawnStage::Supervision | SpawnStage::Publish => {
                        NotStartedReason::SupervisionFailure
                    }
                },
            ),
            SpawnEvidence::Started { pid } => Self::Started {
                pid,
                root: RootExit::Unknown,
                tree: TreeDisposition::Unknown,
                completion: Completion::Unknown { phase, reason },
            },
            SpawnEvidence::Unknown { pid } => Self::Unknown { phase, reason, pid },
        }
    }

    /// Only actual root exit codes are exposed here, even after a cleanup failure.
    pub fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Started {
                root: RootExit::Exited { code },
                ..
            } => Some(*code),
            _ => None,
        }
    }

    /// An acceptance check requires the root to succeed and confirmed tree convergence.
    pub fn passed(&self) -> bool {
        matches!(
            self,
            Self::Started {
                root: RootExit::Exited { code: 0 },
                tree: TreeDisposition::Empty | TreeDisposition::Terminated,
                completion: Completion::Finished,
                ..
            }
        )
    }

    /// Human-readable projection of the evidence. Incomplete execution can still have a
    /// real root exit, so show that observation alongside its completion and cleanup state.
    pub fn description(&self) -> String {
        match self {
            Self::NotStarted { reason, .. } => match reason {
                NotStartedReason::InvalidRequest => "did not start (invalid request)",
                NotStartedReason::ResolutionFailure => {
                    "did not start (execution environment resolution failed)"
                }
                NotStartedReason::MissingProgram => "did not start (missing launch path)",
                NotStartedReason::LockTimeout => "did not start (resource lock timeout)",
                NotStartedReason::Cancelled => "cancelled before starting",
                NotStartedReason::ResourceIo => "did not start (resource I/O failure)",
                NotStartedReason::Nesting => "did not start (invalid resource nesting)",
                NotStartedReason::SpawnFailure => "did not start (spawn failure)",
                NotStartedReason::SupervisionFailure => "did not start (supervision failure)",
            }
            .to_owned(),
            Self::Unknown { .. } => "execution outcome unknown".to_owned(),
            Self::Started {
                root,
                tree,
                completion,
                ..
            } => {
                let observed = match root {
                    RootExit::Exited { code } => format!("exited {code}"),
                    RootExit::Signalled { signal } => format!("signalled {signal}"),
                    RootExit::Unknown => "root exit unknown".to_owned(),
                };
                let status = match completion {
                    Completion::Finished => None,
                    Completion::TimedOut {
                        phase: ExecutionPhase::Drain,
                    } => Some("timed out while draining"),
                    Completion::TimedOut { .. } => Some("timed out"),
                    Completion::Cancelled { .. } => Some("cancelled"),
                    Completion::Unknown { .. } => Some("completion unknown"),
                };
                let mut description = match status {
                    Some(status) => format!("{status}, {observed}"),
                    None => observed,
                };
                if matches!(tree, TreeDisposition::Unknown | TreeDisposition::Inherited) {
                    description.push_str(", process-tree cleanup unconfirmed");
                }
                description
            }
        }
    }
}

/// Identity minted by the execution boundary. It grants no authority and is unrelated
/// to a vendor call ID unless a trusted caller supplies an explicit correlation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(type = "string"))]
pub struct ExecutionId(uuid::Uuid);

impl ExecutionId {
    pub fn new() -> Self {
        Self(uuid::Uuid::now_v7())
    }
}

impl Default for ExecutionId {
    fn default() -> Self {
        Self::new()
    }
}

/// The receipt for one independent execution. It may be transported out of band by the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ExecutionReceipt {
    pub id: ExecutionId,
    pub outcome: ExecutionOutcome,
}

impl ExecutionReceipt {
    pub fn new(outcome: ExecutionOutcome) -> Self {
        Self {
            id: ExecutionId::new(),
            outcome,
        }
    }
}
