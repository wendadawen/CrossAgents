//! Record the permission owner's decision and transport's response separately.

use crossagents_core::driver::{DriverToolIdentity, PermissionRequest};
use crossagents_core::human::ApprovalRecord;
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalDenialReason, ApprovalKey, ApprovalReceipt, ApprovalRequestId,
    ApprovalResolution, ApprovalUnknownReason, ProtocolToolCallLink, RelatedRequest,
};

use super::*;

impl ToolEvidence {
    fn approval_key(&self, request_id: ApprovalRequestId) -> ApprovalKey {
        ApprovalKey {
            agent_id: self.agent,
            session_instance_id: self.instance,
            message_id: None,
            request_id,
        }
    }

    fn approval_link(
        &self,
        key: &ApprovalKey,
        session_id: &Option<String>,
        turn: &DriverTurnRef,
        call_id: &Option<String>,
    ) -> Option<ProtocolToolCallLink> {
        let observation = DriverToolObservation {
            identity: DriverToolIdentity {
                session_id: session_id.clone(),
                turn: turn.clone(),
                request_id: None,
                call_id: call_id.clone(),
            },
            event: DriverToolEvent::Updated {
                title: None,
                lifecycle: None,
            },
        };
        let call = self.key(&observation).ok()?;
        if !self.calls.contains_key(&call) {
            return None;
        }
        ProtocolToolCallLink::from_protocol(call, RelatedRequest::Approval(key.clone()))
    }

    pub(super) async fn approval_resolved(
        &self,
        bus: &EventBus,
        approval_id: ApprovalRequestId,
        request: &PermissionRequest,
        resolution: ApprovalResolution,
        session_id: &Option<String>,
        turn: &DriverTurnRef,
        call_id: &Option<String>,
    ) -> Result<(), CoreError> {
        let key = self.approval_key(approval_id);
        let store = bus.store();
        let record = match store.get_approval(&key).await? {
            Some(record) => {
                // Re-observing the committed decision also carries the exact
                // protocol relation, when known. It cannot replace the owner.
                if record.receipt.resolution().is_none() {
                    // A stream observation must never decide a waiting human
                    // card. The only admissible retry is the authority's
                    // already-chosen fail-closed storage denial.
                    if resolution
                        != (ApprovalResolution::Denied {
                            reason: ApprovalDenialReason::StoreFailed,
                        })
                    {
                        return Err(CoreError::Conflict(
                            "approval owner is still pending".into(),
                        ));
                    }
                    if let Some(settled) = store.settle_approval(&key, resolution).await? {
                        settled.record
                    } else {
                        return Ok(());
                    }
                } else {
                    record
                }
            }
            None => {
                // A driver applying its own policy has no human card. A Guard
                // whose original write failed can also provide the typed denial.
                let mut receipt = ApprovalReceipt::new(key.clone());
                receipt.record_resolution(&key, resolution);
                let record = ApprovalRecord {
                    receipt,
                    card_id: None,
                    deadline: None,
                    kind: request.kind.clone(),
                    title: request.title.clone(),
                    vendor_request: None,
                };
                store.insert_approval(&record, None).await?;
                record
            }
        };
        if let Some(resolution) = record.receipt.resolution() {
            bus.publish(EventKind::AgentApprovalResolved {
                id: self.agent,
                key: key.clone(),
                kind: record.kind,
                title: record.title,
                resolution,
                link: self.approval_link(&key, session_id, turn, call_id),
            })
            .await?;
        }
        Ok(())
    }

    pub(super) async fn approval_delivered(
        &self,
        bus: &EventBus,
        approval_id: ApprovalRequestId,
        delivery: ApprovalDelivery,
        session_id: &Option<String>,
        turn: &DriverTurnRef,
        call_id: &Option<String>,
    ) -> Result<(), CoreError> {
        let key = self.approval_key(approval_id);
        let store = bus.store();
        if store.get_approval(&key).await?.is_none() {
            // Transport-only evidence cannot fill a missing resolution.
            let resolution = ApprovalResolution::Unknown {
                reason: ApprovalUnknownReason::ResolutionLost,
            };
            let mut receipt = ApprovalReceipt::new(key.clone());
            receipt.record_resolution(&key, resolution);
            let record = ApprovalRecord {
                receipt,
                card_id: None,
                deadline: None,
                kind: String::new(),
                title: String::new(),
                vendor_request: None,
            };
            store.insert_approval(&record, None).await?;
        }
        if store.record_approval_delivery(&key, delivery).await? == MergeResult::Applied {
            bus.publish(EventKind::AgentApprovalDelivered {
                id: self.agent,
                key: key.clone(),
                delivery,
                link: self.approval_link(&key, session_id, turn, call_id),
            })
            .await?;
        }
        Ok(())
    }
}
