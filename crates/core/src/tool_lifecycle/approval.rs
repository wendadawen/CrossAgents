use serde::{Deserialize, Serialize};

use crate::driver::PermissionDecision;

use super::{ApprovalKey, MergeResult};

/// The approval owner's final decision and its reason. Expiry is a denial with its
/// own reason. Only the approval owner can resolve a request, under its deadline and
/// authorization rules; this value is an observation of that decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApprovalResolution {
    Allowed {
        reason: ApprovalGrantReason,
        scope: ApprovalScope,
    },
    Denied {
        reason: ApprovalDenialReason,
    },
    Cancelled {
        reason: ApprovalCancellationReason,
    },
    Unknown {
        reason: ApprovalUnknownReason,
    },
}

impl ApprovalResolution {
    /// The fail-closed permission action for this recorded resolution.
    pub fn permission_action(self) -> PermissionDecision {
        match self {
            Self::Allowed {
                scope: ApprovalScope::Once,
                ..
            } => PermissionDecision::Allow,
            Self::Allowed {
                scope: ApprovalScope::Session,
                ..
            } => PermissionDecision::AllowForSession,
            _ => PermissionDecision::Deny,
        }
    }

    fn is_confirmed(self) -> bool {
        !matches!(self, Self::Unknown { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalUnknownReason {
    ResolutionLost,
    Recovery,
    LegacyMissingEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    Once,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalGrantReason {
    Human,
    Policy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDenialReason {
    Human,
    Policy,
    Expired,
    Dismissed,
    RecoveryUnavailable,
    StoreFailed,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalCancellationReason {
    Human,
    Vendor,
    SessionEnded,
    Disconnected,
}

/// The semantic action encoded by the driver after vendor-specific option mapping,
/// and the transport's evidence that the response was delivered. No execution result
/// or authorization follows from this receipt, even when acknowledged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApprovalDelivery {
    pub action: PermissionDecision,
    pub evidence: DeliveryEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeliveryEvidence {
    /// Enqueued locally; delivery has not been observed.
    Queued,
    /// Delivery could not be determined (including a possible partial write).
    Unknown { reason: DeliveryUnknownReason },
    /// The transport positively knows the response was not written.
    WriteFailed { reason: DeliveryFailureReason },
    /// The response was written to the transport, but no peer ACK is known.
    Written,
    /// The protocol explicitly acknowledged this response.
    Acknowledged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryFailureReason {
    QueueClosed,
    DisconnectedBeforeWrite,
    TransportRejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryUnknownReason {
    Disconnected,
    WriteUnconfirmed,
    TransportLost,
    Recovery,
}

/// Immutable request identity and two independent observations. Pending resolution
/// and absent delivery at creation are meaningful. Absent delivery means there is no
/// delivery evidence yet. Neither observation changes the
/// other, nor is a late human answer eligible to override a recorded resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApprovalReceipt {
    key: ApprovalKey,
    resolution: Option<ApprovalResolution>,
    delivery: Option<ApprovalDelivery>,
}

impl ApprovalReceipt {
    pub fn new(key: ApprovalKey) -> Self {
        Self {
            key,
            resolution: None,
            delivery: None,
        }
    }

    pub fn key(&self) -> &ApprovalKey {
        &self.key
    }

    pub fn resolution(&self) -> Option<ApprovalResolution> {
        self.resolution
    }

    pub fn delivery(&self) -> Option<ApprovalDelivery> {
        self.delivery
    }

    /// Unknown can be refined only by evidence of the decision actually made by the
    /// approval owner. A late answer after expiry is not such a decision.
    pub fn record_resolution(
        &mut self,
        key: &ApprovalKey,
        observed: ApprovalResolution,
    ) -> MergeResult {
        if key != &self.key {
            return MergeResult::IdentityMismatch;
        }
        match self.resolution {
            Some(previous) if previous == observed => MergeResult::Duplicate,
            Some(_) if !observed.is_confirmed() => MergeResult::Stale,
            Some(previous) if previous.is_confirmed() => MergeResult::Conflict,
            _ => {
                self.resolution = Some(observed);
                MergeResult::Applied
            }
        }
    }

    /// Transport evidence can advance to a confirmed write or ACK. Replay or weaker
    /// observations cannot discard it. A different action or contradictory confirmed
    /// evidence is a conflict even if the recorded approval resolution is absent.
    pub fn record_delivery(
        &mut self,
        key: &ApprovalKey,
        observed: ApprovalDelivery,
    ) -> MergeResult {
        use DeliveryEvidence::{Acknowledged, Queued, Unknown, WriteFailed, Written};

        if key != &self.key {
            return MergeResult::IdentityMismatch;
        }
        if let Some(previous) = self.delivery {
            if previous == observed {
                return MergeResult::Duplicate;
            }
            if previous.action != observed.action {
                return MergeResult::Conflict;
            }
            match (previous.evidence, observed.evidence) {
                (Queued, _)
                | (Unknown { .. }, WriteFailed { .. } | Written | Acknowledged)
                | (Written, Acknowledged) => {}
                (WriteFailed { .. }, Written | Acknowledged)
                | (Written | Acknowledged, WriteFailed { .. })
                | (WriteFailed { .. }, WriteFailed { .. }) => {
                    return MergeResult::Conflict;
                }
                _ => return MergeResult::Stale,
            }
        }
        self.delivery = Some(observed);
        MergeResult::Applied
    }
}
