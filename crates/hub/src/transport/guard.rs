//! A guarded session's authority for policy and human permission decisions.

use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::watch;

use async_trait::async_trait;
use crossagents_core::driver::PermissionAnswer;
use crossagents_core::human::ApprovalRecord;
use crossagents_core::tool_lifecycle::{
    ApprovalCancellationReason, ApprovalDenialReason, ApprovalKey, ApprovalReceipt,
    ApprovalRequestId, ApprovalResolution, SessionInstanceId,
};
use crossagents_core::{Agent, PermissionDecision, PermissionHandler, PermissionRequest, Store};
use crossagents_orchestrator::Orchestrator;
use crossagents_orchestrator::approval::{permission_action, policy_resolution};

pub(crate) struct Guard {
    /// Known once the hub has started: sessions taken over at startup get their guard
    /// before the orchestrator exists.
    pub orchestrator: Arc<OnceLock<Arc<Orchestrator>>>,
    pub agent: Agent,
    pub store: Arc<dyn Store>,
    pub instance: OnceLock<SessionInstanceId>,
    pub cancelled: watch::Sender<ApprovalCancellationReason>,
    pub closed: Mutex<Option<ApprovalCancellationReason>>,
}

#[async_trait]
impl PermissionHandler for Guard {
    async fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        self.decide_with_receipt(ApprovalRequestId::new(), request)
            .await
            .decision
    }

    fn bind_approval_session(&self, instance: SessionInstanceId) {
        if let Err(other) = self.instance.set(instance) {
            if self.instance.get() != Some(&other) {
                *self
                    .closed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(ApprovalCancellationReason::Disconnected);
                tracing::error!("permission callback was reused across session instances");
            }
        }
    }

    async fn decide_with_receipt(
        &self,
        request_id: ApprovalRequestId,
        request: &PermissionRequest,
    ) -> PermissionAnswer {
        // This session started guarded. A saved policy change takes effect on
        // its next session, never on the live request.
        let recovery = || {
            policy_resolution(request).unwrap_or(ApprovalResolution::Denied {
                reason: ApprovalDenialReason::RecoveryUnavailable,
            })
        };
        let cancelled = self.cancelled.subscribe();
        let closed = *self
            .closed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let resolution = if let Some(reason) = closed {
            ApprovalResolution::Cancelled { reason }
        } else if let Some(instance) = self.instance.get().copied() {
            let key = ApprovalKey {
                agent_id: self.agent.id,
                session_instance_id: instance,
                // The vendor protocol may omit the turn. Correlation happens in
                // the stream; the request remains independently identifiable.
                message_id: None,
                request_id,
            };
            if let Some(orchestrator) = self.orchestrator.get() {
                orchestrator
                    .decide_approval(&self.agent, &key, request, cancelled)
                    .await
            } else {
                let resolution = recovery();
                let mut receipt = ApprovalReceipt::new(key.clone());
                receipt.record_resolution(&key, resolution);
                let record = ApprovalRecord {
                    receipt,
                    card_id: None,
                    deadline: None,
                    kind: request.kind.clone(),
                    title: request.title.clone(),
                    vendor_request: (!request.id.is_empty())
                        .then(|| (request.id.clone(), request.turn_id.clone())),
                };
                if let Err(error) = self.store.insert_approval(&record, None).await {
                    tracing::warn!(%error, "cannot persist recovery approval");
                    ApprovalResolution::Denied {
                        reason: if matches!(error, crossagents_core::CoreError::Conflict(_)) {
                            ApprovalDenialReason::RecoveryUnavailable
                        } else {
                            ApprovalDenialReason::StoreFailed
                        },
                    }
                } else {
                    resolution
                }
            }
        } else {
            recovery()
        };
        PermissionAnswer {
            decision: permission_action(resolution),
            resolution,
        }
    }

    async fn cancel_approvals(&self, reason: ApprovalCancellationReason) {
        if matches!(
            reason,
            ApprovalCancellationReason::Disconnected | ApprovalCancellationReason::SessionEnded
        ) {
            *self
                .closed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(reason);
        }
        self.cancelled.send_replace(reason);
        if let (Some(instance), Some(orchestrator)) = (self.instance.get(), self.orchestrator.get())
        {
            if let Err(error) = orchestrator
                .cancel_session_approvals(*instance, reason)
                .await
            {
                tracing::warn!(%error, "cannot settle cancelled session approvals");
            }
        }
    }
}
