use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crossagents_core::QueuedReason;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    /// The credential is valid but its level is too low.
    Forbidden,
    NotFound,
    Conflict,
    /// The agent process or its protocol failed.
    AgentError,
    /// A request reached the hub but its outcome with the agent is unknown: a write timed
    /// out with no answer, so it may or may not have arrived. Clients must not offer to
    /// resend it blindly.
    OutcomeUnknown,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiErrorBody {
    pub code: ErrorCode,
    pub message: String,
    /// The files in the way, when the conflict is about a directory's changes (deleting a
    /// run whose checkout has uncommitted work).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub files: Option<Vec<String>>,
    /// Why a message was refused, when the error is about delivering one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<QueuedReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiError {
    pub error: ApiErrorBody,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            error: ApiErrorBody {
                code,
                message: message.into(),
                files: None,
                reason: None,
            },
        }
    }

    /// The same error, saying why a message was refused.
    pub fn with_reason(mut self, reason: QueuedReason) -> Self {
        self.error.reason = Some(reason);
        self
    }
}
