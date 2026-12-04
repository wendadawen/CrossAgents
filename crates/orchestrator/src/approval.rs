//! Asking the person before dangerous actions: what counts as
//! dangerous, and the question that holds the agent's request until they answer.

use chrono::Utc;
use crossagents_core::{
    Agent, AskPolicy, CoreError, EventKind, HumanAction, HumanItem, HumanItemKind,
    HumanItemStatus, PermissionRequest, Run, RunPolicy, Task,
};

use crossagents_core::human::{ApprovalRecord, ApprovalSettlement};
use crossagents_core::tool_lifecycle::{
    ApprovalCancellationReason, ApprovalDenialReason, ApprovalGrantReason, ApprovalKey,
    ApprovalReceipt, ApprovalResolution, ApprovalScope, SessionInstanceId,
};

use crate::engine::{Orchestrator, lock_unpoisoned};

mod policy;
pub use policy::{effective_permission, permission_action, policy_resolution, unguarded, unusable_for};
pub(crate) use policy::validate_team_permission;

use policy::{danger, policy_grant};

pub(crate) const ALLOW: &str = "允许";
pub(crate) const DENY: &str = "拒绝";

/// How long an approval waits when the run sets no answer timeout.
const DEFAULT_WAIT_MINUTES: f64 = 30.0;

fn denied(reason: ApprovalDenialReason) -> ApprovalResolution {
    ApprovalResolution::Denied { reason }
}

/// A dropped permission future cannot leave an authorizable card or an
/// in-memory waiter. Settlement still runs through the same per-card lock.
struct ApprovalWait<'a> {
    owner: &'a Orchestrator,
    record: ApprovalRecord,
}

impl Drop for ApprovalWait<'_> {
    fn drop(&mut self) {
        let Some(id) = self.record.card_id.as_deref() else {
            return;
        };
        if lock_unpoisoned(&self.owner.approvals).remove(id).is_none() {
            return;
        }
        let Some(owner) = self.owner.weak_self.upgrade() else {
            return;
        };
        let record = self.record.clone();
        tokio::spawn(async move {
            if let Some(id) = record.card_id.as_deref() {
                let _card = owner.lock_card(id).await;
                if let Err(error) = owner
                    .finish_approval(
                        &record,
                        ApprovalResolution::Cancelled {
                            reason: ApprovalCancellationReason::Disconnected,
                        },
                    )
                    .await
                {
                    tracing::warn!(%error, "cannot settle abandoned approval");
                }
            }
        });
    }
}

impl Orchestrator {
    /// Decides a guarded request. The approval identity was established by the
    /// runtime before the permission callback; a human card never grants a new
    /// authorization to a different request.
    pub async fn decide_approval(
        &self,
        agent: &Agent,
        key: &ApprovalKey,
        request: &PermissionRequest,
        mut cancelled: tokio::sync::watch::Receiver<ApprovalCancellationReason>,
    ) -> ApprovalResolution {
        if key.agent_id != agent.id {
            return denied(ApprovalDenialReason::RecoveryUnavailable);
        }
        if cancelled.has_changed().unwrap_or(false) {
            let reason = *cancelled.borrow_and_update();
            return self
                .policy_approval(key, request, ApprovalResolution::Cancelled { reason })
                .await;
        }
        let Some(why) = danger(request) else {
            return self.policy_approval(key, request, policy_grant()).await;
        };
        let found = self.task_for_agent(agent.id).await;
        let policy: RunPolicy = match &found {
            Some((run, _)) => run.config.policy.clone(),
            None => crate::team::chat_policy(agent),
        };
        if policy.human_ask == AskPolicy::Deny {
            return self
                .policy_approval(key, request, denied(ApprovalDenialReason::Policy))
                .await;
        }
        let minutes = if policy.human_ask == AskPolicy::Timeout {
            policy.ask_timeout_minutes
        } else {
            DEFAULT_WAIT_MINUTES
        };
        let who = self.person_name(agent, found.as_ref()).await;
        let now = Utc::now();
        let deadline = now + crate::human::ask_timeout_duration(minutes);
        let item = HumanItem {
            id: format!("a-{}", uuid::Uuid::new_v4().simple()),
            detail: None,
            kind: HumanItemKind::Question,
            from: agent.id,
            run_id: found.as_ref().map(|(run, _)| run.id),
            task_id: found.as_ref().map(|(_, task)| task.id),
            text: format!("{who} 想要执行（{why}）：\n{}", request.title),
            options: vec![ALLOW.into(), DENY.into()],
            default: Some(DENY.into()),
            timeout_at: Some(deadline),
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: Some(HumanAction::Approval),
            created_at: now,
        };
        let record = ApprovalRecord {
            receipt: ApprovalReceipt::new(key.clone()),
            card_id: Some(item.id.clone()),
            deadline: Some(deadline),
            kind: request.kind.clone(),
            title: request.title.clone(),
            vendor_request: (!request.id.is_empty())
                .then(|| (request.id.clone(), request.turn_id.clone())),
        };
        let id = item.id.clone();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let _wait = ApprovalWait {
            owner: self,
            record: record.clone(),
        };
        // Register before publishing the card. The card lock covers registration,
        // insertion and the initial event, including a concurrent API answer.
        {
            let _card = self.lock_card(&id).await;
            lock_unpoisoned(&self.approvals).insert(id.clone(), tx);
            if let Err(error) = self.store.insert_approval(&record, Some(&item)).await {
                tracing::warn!(%error, "cannot persist pending approval");
                return denied(if matches!(error, CoreError::Conflict(_)) {
                    ApprovalDenialReason::RecoveryUnavailable
                } else {
                    ApprovalDenialReason::StoreFailed
                });
            }
            self.publish(EventKind::HumanAsked { item }).await;
        }
        loop {
            let wait = (deadline - Utc::now()).to_std().unwrap_or_default();
            tokio::select! {
                biased;
                result = &mut rx => {
                    return result.unwrap_or_else(|_| denied(ApprovalDenialReason::Disconnected));
                }
                changed = cancelled.changed() => {
                    let reason = if changed.is_ok() {
                        *cancelled.borrow_and_update()
                    } else {
                        ApprovalCancellationReason::Disconnected
                    };
                    let _card = self.lock_card(&id).await;
                    if let Err(error) = self.finish_approval(&record, ApprovalResolution::Cancelled { reason }).await {
                        tracing::warn!(%error, "cannot cancel approval");
                        return denied(ApprovalDenialReason::StoreFailed);
                    }
                }
                _ = tokio::time::sleep(wait) => {
                    let _card = self.lock_card(&id).await;
                    // A timely decision may have committed while the timer waited
                    // for this same card lock. Return its already-settled receipt.
                    if let Ok(committed) = rx.try_recv() {
                        return committed;
                    }
                    match self.finish_approval(&record, denied(ApprovalDenialReason::Expired)).await {
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            if Utc::now() >= deadline {
                                return denied(ApprovalDenialReason::RecoveryUnavailable);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "cannot expire approval");
                            return denied(ApprovalDenialReason::StoreFailed);
                        }
                    }
                }
            }
        }
    }

    async fn policy_approval(
        &self,
        key: &ApprovalKey,
        request: &PermissionRequest,
        resolution: ApprovalResolution,
    ) -> ApprovalResolution {
        let mut receipt = ApprovalReceipt::new(key.clone());
        receipt.record_resolution(key, resolution);
        let record = ApprovalRecord {
            receipt,
            card_id: None,
            deadline: None,
            kind: request.kind.clone(),
            title: request.title.clone(),
            vendor_request: (!request.id.is_empty())
                .then(|| (request.id.clone(), request.turn_id.clone())),
        };
        match self.store.insert_approval(&record, None).await {
            Ok(()) => resolution,
            Err(error) => {
                tracing::warn!(%error, "cannot persist policy approval");
                denied(if matches!(error, CoreError::Conflict(_)) {
                    ApprovalDenialReason::RecoveryUnavailable
                } else {
                    ApprovalDenialReason::StoreFailed
                })
            }
        }
    }

    pub(crate) fn fail_approval_waiter(&self, id: &str) {
        if let Some(tx) = lock_unpoisoned(&self.approvals).remove(id) {
            let _ = tx.send(denied(ApprovalDenialReason::StoreFailed));
        }
    }

    fn approval_waiting(&self, id: &str) -> bool {
        lock_unpoisoned(&self.approvals)
            .get(id)
            .is_some_and(|tx| !tx.is_closed())
    }

    /// Used under the card lock by all decision paths, including recovery and expiry.
    async fn finish_approval(
        &self,
        record: &ApprovalRecord,
        resolution: ApprovalResolution,
    ) -> Result<Option<ApprovalSettlement>, CoreError> {
        let id = record.card_id.as_deref();
        let result = self
            .store
            .settle_approval(record.receipt.key(), resolution)
            .await;
        let settlement = match result {
            Ok(Some(settlement)) => settlement,
            Ok(None) => return Ok(None),
            Err(error) => {
                // Storage failure never releases an allow. A later sweep can
                // settle the orphan even when this storage attempt failed.
                if let Some(id) = id {
                    self.fail_approval_waiter(id);
                }
                // If storage is available again, preserve the actual denial.
                if let Ok(Some(failed)) = self
                    .store
                    .settle_approval(
                        record.receipt.key(),
                        denied(ApprovalDenialReason::StoreFailed),
                    )
                    .await
                {
                    if let Err(error) = self.publish_approval_card(&failed).await {
                        tracing::warn!(%error, "cannot publish failed approval settlement");
                    }
                }
                return Err(error);
            }
        };
        let committed = match self.publish_approval_card(&settlement).await {
            Ok(committed) => committed,
            Err(error) => {
                if let Some(id) = id {
                    self.fail_approval_waiter(id);
                }
                return Err(error);
            }
        };
        if let Some(id) = id {
            if let Some(tx) = lock_unpoisoned(&self.approvals).remove(id) {
                let _ = tx.send(committed);
            }
        }
        Ok(Some(settlement))
    }

    async fn publish_approval_card(
        &self,
        settlement: &ApprovalSettlement,
    ) -> Result<ApprovalResolution, CoreError> {
        let record = &settlement.record;
        let resolution = record.receipt.resolution().ok_or_else(|| {
            CoreError::Storage("approval settlement has no committed resolution".into())
        })?;
        self.publish(EventKind::AgentApprovalResolved {
            id: record.receipt.key().agent_id,
            key: record.receipt.key().clone(),
            kind: record.kind.clone(),
            title: record.title.clone(),
            resolution,
            link: None,
        })
        .await;
        if let Some(item) = &settlement.card {
            let event = if item.status == HumanItemStatus::Dismissed {
                EventKind::HumanDismissed {
                    id: item.id.clone(),
                }
            } else {
                EventKind::HumanAnswered { item: item.clone() }
            };
            self.publish(event).await;
        }
        Ok(resolution)
    }

    pub(crate) async fn answer_approval_locked(
        &self,
        item: HumanItem,
        answer: Option<&str>,
    ) -> Result<HumanItem, CoreError> {
        let conflict =
            || CoreError::Conflict(format!("{} is no longer waiting for approval", item.id));
        let record = match self.store.approval_for_card(&item.id).await {
            Ok(record) => record.ok_or_else(conflict)?,
            Err(error) => {
                self.fail_approval_waiter(&item.id);
                return Err(error);
            }
        };
        if record.receipt.resolution().is_some() || item.status != HumanItemStatus::Open {
            return Err(conflict());
        }
        let requested = if !self.approval_waiting(&item.id) {
            denied(ApprovalDenialReason::RecoveryUnavailable)
        } else if let Some(answer) = answer {
            if answer == ALLOW {
                ApprovalResolution::Allowed {
                    reason: ApprovalGrantReason::Human,
                    scope: ApprovalScope::Once,
                }
            } else {
                denied(ApprovalDenialReason::Human)
            }
        } else {
            denied(ApprovalDenialReason::Dismissed)
        };
        let settlement = self
            .finish_approval(&record, requested)
            .await?
            .ok_or_else(conflict)?;
        if settlement.record.receipt.resolution() != Some(requested)
            || requested == denied(ApprovalDenialReason::RecoveryUnavailable)
        {
            return Err(conflict());
        }
        settlement.card.ok_or_else(conflict)
    }

    /// Reconciles all approvals, independent of the paginated human-item list.
    pub(crate) async fn reconcile_approvals(&self) -> Result<(), CoreError> {
        for record in self.store.pending_approvals().await? {
            let Some(id) = record.card_id.as_deref() else {
                continue;
            };
            let _card = self.lock_card(id).await;
            let resolution = if record
                .deadline
                .is_some_and(|deadline| deadline <= Utc::now())
            {
                denied(ApprovalDenialReason::Expired)
            } else if !self.approval_waiting(id) {
                denied(ApprovalDenialReason::RecoveryUnavailable)
            } else {
                continue;
            };
            self.finish_approval(&record, resolution).await?;
        }
        Ok(())
    }

    /// Used when a known driver session has stopped or has lost its transport.
    pub async fn cancel_session_approvals(
        &self,
        instance: SessionInstanceId,
        reason: ApprovalCancellationReason,
    ) -> Result<(), CoreError> {
        for record in self.store.pending_approvals().await? {
            if record.receipt.key().session_instance_id != instance {
                continue;
            }
            if let Some(id) = record.card_id.as_deref() {
                let _card = self.lock_card(id).await;
                self.finish_approval(&record, ApprovalResolution::Cancelled { reason })
                    .await?;
            }
        }
        Ok(())
    }

    /// The human queue and live execution use the same observable pending state.
    pub async fn human_items(&self, open_only: bool) -> Result<Vec<HumanItem>, CoreError> {
        let now = Utc::now();
        let pending: std::collections::HashSet<_> = self
            .store
            .pending_approvals()
            .await?
            .into_iter()
            .filter(|record| record.deadline.is_some_and(|deadline| deadline > now))
            .filter_map(|record| record.card_id)
            .filter(|id| self.approval_waiting(id))
            .collect();
        let mut items = self.store.list_human_items(open_only).await?;
        items.retain(|item| {
            item.action != Some(HumanAction::Approval)
                || item.status != HumanItemStatus::Open
                || (pending.contains(&item.id)
                    && self.approval_waiting(&item.id)
                    && item
                        .timeout_at
                        .is_some_and(|deadline| deadline > Utc::now()))
        });
        // The regular human-card page can be full of unrelated questions. Actual
        // pending approvals must still be visible until their owner settles them.
        if open_only {
            let included: std::collections::HashSet<_> =
                items.iter().map(|item| item.id.clone()).collect();
            for id in pending.difference(&included) {
                let item = self.store.get_human_item(id).await?;
                if item.status == HumanItemStatus::Open
                    && self.approval_waiting(id)
                    && item
                        .timeout_at
                        .is_some_and(|deadline| deadline > Utc::now())
                {
                    items.push(item);
                }
            }
            items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        }
        Ok(items)
    }

    /// Who the person knows `agent` as: a task's worker goes by its name, with its task.
    async fn person_name(&self, agent: &Agent, found: Option<&(Run, Task)>) -> String {
        let Some((run, task)) = found.filter(|(_, task)| task.assignee == Some(agent.id)) else {
            return agent.name.clone();
        };
        let template = task.worker_template.unwrap_or(run.config.worker);
        match self.store.get_agent(template).await {
            Ok(teammate) if teammate.id != agent.id => {
                format!("{}（任务 #{}）", teammate.name, task.key)
            }
            _ => agent.name.clone(),
        }
    }
}
