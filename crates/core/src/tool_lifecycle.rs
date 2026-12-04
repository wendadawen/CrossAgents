//! Authoritative evidence contract for tool calls, actual executions and approvals.
//!
//! Vendor facts describe observed calls; the execution boundary owns records of actual
//! work. The approval owner reports a single resolution, and the driver's transport
//! reports delivery independently. None of these facts grants authorization or initiates
//! work. Persist/replay them without credentials, command bodies, arguments or results.

mod approval;
mod identity;
mod outcome;

pub use approval::{
    ApprovalCancellationReason, ApprovalDelivery, ApprovalDenialReason, ApprovalGrantReason,
    ApprovalReceipt, ApprovalResolution, ApprovalScope, ApprovalUnknownReason, DeliveryEvidence,
    DeliveryFailureReason, DeliveryUnknownReason,
};
pub use identity::{
    ApprovalKey, ApprovalRequestId, McpExecutionKey, McpRequestId, McpRequestKey, ProtocolToolCallLink,
    RelatedRequest, SessionInstanceId, ToolCallKey,
};
pub use outcome::{
    CancellationEvidence, ExecutorFailureReason, FailureEvidence, McpFailureReason,
    McpTransportFailureReason, RefusalEvidence, SuccessEvidence, ToolOutcome, UnknownEvidence,
};

use serde::{Deserialize, Serialize};

use crate::exec::ExecutionId;

/// A pending or running observation, or a terminal outcome backed by typed evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ToolLifecycle {
    Pending,
    Running,
    Terminal { outcome: ToolOutcome },
}

/// The result of incorporating an observation into an existing record. Conflict and
/// identity mismatch leave the existing record unchanged and should be diagnosed by
/// the event owner. Applied never authorizes an action, including for a duplicate request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeResult {
    Applied,
    Duplicate,
    Stale,
    Conflict,
    IdentityMismatch,
}

/// A lifecycle tied to one immutable identity. The same transition function is used
/// for vendor calls, MCP executions, or a local executor's execution id. Creation from
/// a terminal observation is valid when the identity is known but a start was missed.
/// This is a pure evidence reducer; ownership, persistence and admission deduplication
/// belong to the caller. No transition implies permission to execute/retry a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LifecycleRecord<K> {
    key: K,
    lifecycle: ToolLifecycle,
}

/// Vendor observation, separate from any linked MCP or local execution receipt.
pub type ToolCallLifecycle = LifecycleRecord<ToolCallKey>;
/// The request admission/transport observation, which may end before execution.
pub type McpRequestLifecycle = LifecycleRecord<McpRequestKey>;
/// The actual tool handler execution, irrespective of response delivery.
pub type McpExecutionLifecycle = LifecycleRecord<McpExecutionKey>;
pub type ExecutionLifecycle = LifecycleRecord<ExecutionId>;

impl<K: PartialEq> LifecycleRecord<K> {
    pub fn new(key: K, lifecycle: ToolLifecycle) -> Self {
        Self { key, lifecycle }
    }

    pub fn key(&self) -> &K {
        &self.key
    }

    pub fn lifecycle(&self) -> &ToolLifecycle {
        &self.lifecycle
    }

    /// Incorporate only an observation of this identity. A late confirmed terminal
    /// outcome can refine Unknown. A confirmed terminal outcome is immutable, even
    /// if a subsequent terminal observation disagrees with its evidence.
    pub fn observe(&mut self, key: &K, observed: ToolLifecycle) -> MergeResult {
        use ToolLifecycle::{Pending, Running, Terminal};

        if key != &self.key {
            return MergeResult::IdentityMismatch;
        }
        if self.lifecycle == observed {
            return MergeResult::Duplicate;
        }
        match (self.lifecycle, observed) {
            (Pending, Running | Terminal { .. }) | (Running, Terminal { .. }) => {}
            (Terminal { outcome: previous }, Terminal { outcome: next }) => {
                if !next.is_confirmed() {
                    return MergeResult::Stale;
                }
                if previous.is_confirmed() {
                    return MergeResult::Conflict;
                }
            }
            _ => return MergeResult::Stale,
        }
        self.lifecycle = observed;
        MergeResult::Applied
    }
}

#[cfg(test)]
mod tests;
