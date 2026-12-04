use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use crossagents_core::{
    Agent, AgentId, CoreError, Envelope, EventKind, MessageId, MessageSource, NoticeClass,
    PendingNotice,
};

use super::{compose_notices, is_continuation, version_reserved};
use crate::runtime::inbox::Inbox;
use crate::runtime::{Runtime, publish};

impl Runtime {
    /// Automatic wakes of one version that failed. After this many, it only rides along.
    const fn notice_auto_limit() -> u32 {
        2
    }

    fn can_start_wake(&self, id: AgentId, row: &PendingNotice) -> bool {
        let reserved = self.inner.notice_state.reserved_versions(id);
        row.carried_by.is_none()
            && row.wake_tries < Self::notice_auto_limit()
            && !version_reserved(row, &reserved)
    }

    /// If the continuation was the wake trigger, a silent or not-yet-due batch that rode
    /// along must return to its usual schedule instead of starting an automatic turn.
    pub(super) fn carrier_should_wake(
        &self,
        id: AgentId,
        message: MessageId,
        rows: &[PendingNotice],
    ) -> bool {
        let free: Vec<_> = rows
            .iter()
            .cloned()
            .map(|mut row| {
                if row.carried_by == Some(message) {
                    row.carried_by = None;
                }
                row
            })
            .collect();
        self.should_wake(id, &free)
    }

    fn free_rows(&self, id: AgentId, rows: &[PendingNotice]) -> Vec<PendingNotice> {
        let reserved = self.inner.notice_state.reserved_versions(id);
        rows.iter()
            .filter(|row| row.carried_by.is_none() && !version_reserved(row, &reserved))
            .cloned()
            .collect()
    }

    pub(in crate::runtime) fn should_wake(&self, id: AgentId, rows: &[PendingNotice]) -> bool {
        let mut immediate = false;
        let mut first: Option<DateTime<Utc>> = None;
        let mut last: Option<DateTime<Utc>> = None;
        for row in rows.iter().filter(|row| self.can_start_wake(id, row)) {
            if row.class.wakes_immediately() {
                immediate = true;
            }
            if row.class == NoticeClass::Batch {
                first = Some(first.map_or(row.first_at, |at| at.min(row.first_at)));
                last = Some(last.map_or(row.updated_at, |at| at.max(row.updated_at)));
            }
        }
        if immediate {
            return true;
        }
        match (first, last) {
            (Some(first), Some(last)) => {
                Utc::now()
                    >= batch_deadline(
                        first,
                        last,
                        self.inner.notice_state.quiet(),
                        self.inner.notice_state.max_wait(),
                    )
            }
            _ => false,
        }
    }

    /// The inbox holding queued messages for `id`, whether already live or still starting (`carried`).
    /// Locks `live` before `carried` to match `install` and `deliver_once`, so an open completing
    /// concurrently cannot fall between the two checks.
    async fn active_inbox(&self, id: AgentId) -> Option<Arc<Inbox>> {
        let live_map = self.inner.live.lock().await;
        if let Some(live) = live_map.get(&id).filter(|l| !l.inbox.is_closed()) {
            return Some(live.inbox.clone());
        }
        self.inner.carried.lock().await.get(&id).cloned()
    }

    pub(in crate::runtime) async fn has_waiting_digest(&self, id: AgentId) -> bool {
        let Some(message) = self.inner.notice_state.digest_message(id) else {
            return false;
        };
        self.active_inbox(id)
            .await
            .is_some_and(|inbox| inbox.is_waiting(message))
    }

    /// Rows a waiting wake should show: ones it already carries, plus ones nobody has.
    fn rows_for_digest(
        &self,
        id: AgentId,
        rows: &[PendingNotice],
        message: MessageId,
    ) -> Vec<PendingNotice> {
        let reserved = self.inner.notice_state.reserved_versions(id);
        rows.iter()
            .filter(|row| {
                if version_reserved(row, &reserved) {
                    return false;
                }
                match row.carried_by {
                    Some(by) => by == message,
                    None => true,
                }
            })
            .cloned()
            .collect()
    }

    /// The wake left the queue without being read. Its rows stay, and this counts as one
    /// failed automatic wake so a dead session cannot be woken every second.
    async fn release_withdrawn(&self, agent: &Agent, message: MessageId) {
        self.inner.notice_state.clear_digest_if(agent.id, message);
        if let Err(err) = self.store().settle_carried_notices(message, false).await {
            tracing::warn!(agent = %agent.name, error = %err, "cannot release notices from a withdrawn wake");
        }
    }

    /// Writes the pending notices into the waiting wake, or queues a new one when it is time.
    /// Caller holds [`super::NoticeState::gate`].
    pub(in crate::runtime) async fn sync_digest(
        &self,
        agent: &Agent,
        rows: &[PendingNotice],
    ) -> Result<(), CoreError> {
        let mut rows = rows.to_vec();
        if let Some(message) = self.inner.notice_state.digest_message(agent.id) {
            let active = self.rows_for_digest(agent.id, &rows, message);
            let lost_continuation = self
                .inner
                .notice_state
                .rows_of_digest(agent.id, message)
                .is_some_and(|previous| {
                    previous.iter().any(|row| {
                        is_continuation(row)
                            && !active.iter().any(|current| {
                                current.topic == row.topic && current.updated_at == row.updated_at
                            })
                    })
                });
            if active.is_empty()
                || (lost_continuation && !self.carrier_should_wake(agent.id, message, &active))
            {
                if self.inner.notice_state.is_inflight(message) {
                    return Ok(());
                }
                if let Some(inbox) = self.active_inbox(agent.id).await {
                    let _admission = inbox.admit.lock().await;
                    if inbox.withdraw(message) {
                        self.inner.notice_state.clear_digest_if(agent.id, message);
                        self.withdraw_obsolete_prompt(agent.id, message).await;
                    } else if self.inner.notice_state.is_inflight(message) {
                        return Ok(());
                    } else {
                        self.release_withdrawn(agent, message).await;
                    }
                } else {
                    self.release_withdrawn(agent, message).await;
                }
            } else if self.update_waiting(agent, message, &active).await? {
                return Ok(());
            }
            rows = self.pending_for_delivery(agent.id).await?;
        }
        let active = self.free_rows(agent.id, &rows);
        if active.is_empty() || !self.should_wake(agent.id, &active) {
            return Ok(());
        }
        self.queue_wake(agent, &active).await
    }

    async fn update_waiting(
        &self,
        agent: &Agent,
        message: MessageId,
        rows: &[PendingNotice],
    ) -> Result<bool, CoreError> {
        let Some(inbox) = self.active_inbox(agent.id).await else {
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        };
        let _admission = inbox.admit.lock().await;
        if !inbox.is_waiting(message) {
            // The turn already has this message. New rows stay free for the next wake.
            if self.inner.notice_state.is_inflight(message) {
                return Ok(false);
            }
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        }
        let versions: Vec<(String, DateTime<Utc>)> = rows
            .iter()
            .map(|row| (row.topic.clone(), row.updated_at))
            .collect();
        if self.inner.notice_state.digest_versions(agent.id) == versions {
            self.store()
                .mark_notices_carried(agent.id, &versions, message)
                .await?;
            self.publish_carried(agent.id, message, rows).await;
            return Ok(true);
        }
        let (text, _) = compose_notices(rows);
        if !inbox.update(message, &text) {
            if self.inner.notice_state.is_inflight(message) {
                return Ok(false);
            }
            self.release_withdrawn(agent, message).await;
            return Ok(false);
        }
        self.inner.notice_state.set_digest(agent.id, message, rows);
        self.store()
            .mark_notices_carried(agent.id, &versions, message)
            .await?;
        self.publish_carried(agent.id, message, rows).await;
        publish(
            &self.inner.bus,
            EventKind::AgentInputUpdated {
                id: agent.id,
                message_id: message,
                text,
            },
        )
        .await;
        Ok(true)
    }

    async fn queue_wake(&self, agent: &Agent, rows: &[PendingNotice]) -> Result<(), CoreError> {
        let (text, _) = compose_notices(rows);
        let versions: Vec<(String, DateTime<Utc>)> = rows
            .iter()
            .map(|row| (row.topic.clone(), row.updated_at))
            .collect();
        let message = MessageId::new();
        // Record the digest before the message can be popped, so the turn marks these
        // versions in flight instead of waking them again.
        self.inner.notice_state.set_digest(agent.id, message, rows);
        if let Err(err) = self
            .store()
            .mark_notices_carried(agent.id, &versions, message)
            .await
        {
            self.inner.notice_state.clear_digest_if(agent.id, message);
            return Err(err);
        }
        let envelope = Envelope {
            id: message,
            from: MessageSource::Notice,
            text,
            reply_to: None,
            attachments: Vec::new(),
        };
        if let Err(err) = self
            .deliver_once(agent.id, envelope, false, None, None, rows)
            .await
        {
            if let Err(release) = self.store().settle_carried_notices(message, false).await {
                tracing::warn!(agent = %agent.name, error = %release, "cannot release notices after a failed wake");
            }
            self.inner.notice_state.clear_digest_if(agent.id, message);
            return Err(err);
        }
        Ok(())
    }

    pub(super) async fn withdraw_waiting_digest(
        &self,
        id: AgentId,
        inbox: Option<&Inbox>,
    ) -> Option<MessageId> {
        let message = self.inner.notice_state.digest_message(id)?;
        if let Some(inbox) = inbox {
            if inbox.is_waiting(message) && inbox.withdraw(message) {
                self.inner.notice_state.clear_digest_if(id, message);
                return Some(message);
            }
            return None;
        }
        None
    }
}

fn batch_deadline(
    first_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    quiet: Duration,
    max_wait: Duration,
) -> DateTime<Utc> {
    let quiet_at = updated_at + ChronoDuration::from_std(quiet).unwrap_or(ChronoDuration::MAX);
    let max_at = first_at + ChronoDuration::from_std(max_wait).unwrap_or(ChronoDuration::MAX);
    quiet_at.min(max_at)
}
