use chrono::{DateTime, Utc};
use crossagents_core::{
    AgentId, CoreError, HumanItem, MessageId, Note, NoteScope, NoticeClass, PendingNotice,
    Reminder, RunId, Watch,
};

use crossagents_core::human::{ApprovalRecord, ApprovalSettlement, HumanAction, HumanItemStatus};
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalDenialReason, ApprovalGrantReason, ApprovalKey, ApprovalResolution,
    MergeResult,
};

use crate::{SqlEnum, SqliteStore, storage, time_from};

fn carried_by_from(value: Option<String>) -> Option<MessageId> {
    value.and_then(|text| text.parse().ok())
}

fn wake_tries_from(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn note_context(
    scope: NoteScope,
    run: Option<RunId>,
    work: Option<crossagents_core::WorkId>,
) -> String {
    match scope {
        NoteScope::Run => run.map(|id| id.to_string()).unwrap_or_default(),
        NoteScope::Team => work.map(|id| id.to_string()).unwrap_or_default(),
    }
}

fn scope_name(scope: NoteScope) -> &'static str {
    match scope {
        NoteScope::Run => "run",
        NoteScope::Team => "team",
    }
}

impl SqliteStore {
    pub(super) async fn insert_reminder_impl(&self, reminder: &Reminder) -> Result<(), CoreError> {
        sqlx::query("INSERT INTO reminders (id, owner, due_at, data) VALUES (?, ?, ?, ?)")
            .bind(&reminder.id)
            .bind(reminder.owner.to_string())
            .bind(reminder.due_at.to_rfc3339())
            .bind(serde_json::to_string(reminder).map_err(storage)?)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn list_reminders_impl(
        &self,
        owner: Option<AgentId>,
    ) -> Result<Vec<Reminder>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM reminders WHERE ?1 IS NULL OR owner = ?1 ORDER BY due_at",
        )
        .bind(owner.map(|o| o.to_string()))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn delete_reminder_impl(&self, id: &str) -> Result<(), CoreError> {
        let result = sqlx::query("DELETE FROM reminders WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "reminder",
                id: id.to_owned(),
            });
        }
        Ok(())
    }

    pub(super) async fn upsert_pending_notice_impl(
        &self,
        notice: &PendingNotice,
    ) -> Result<PendingNotice, CoreError> {
        let row: (String, String, String, String, Option<String>, i64) = sqlx::query_as(
            "INSERT INTO pending_notices (agent, topic, line, class, first_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(agent, topic) DO UPDATE SET
                line = excluded.line,
                class = excluded.class,
                updated_at = excluded.updated_at,
                carried_by = NULL,
                wake_tries = 0
             RETURNING line, class, first_at, updated_at, carried_by, wake_tries",
        )
        .bind(notice.agent.to_string())
        .bind(&notice.topic)
        .bind(&notice.line)
        .bind(notice.class.as_str())
        .bind(notice.first_at.to_rfc3339())
        .bind(notice.updated_at.to_rfc3339())
        .fetch_one(&self.pool)
        .await
        .map_err(storage)?;
        Ok(PendingNotice {
            agent: notice.agent,
            topic: notice.topic.clone(),
            line: row.0,
            class: row.1.parse().map_err(storage)?,
            first_at: time_from(&row.2)?,
            updated_at: time_from(&row.3)?,
            carried_by: carried_by_from(row.4),
            wake_tries: wake_tries_from(row.5),
        })
    }

    pub(super) async fn list_pending_notices_impl(
        &self,
        agent: Option<AgentId>,
    ) -> Result<Vec<PendingNotice>, CoreError> {
        type PendingNoticeRow = (
            String,
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            i64,
        );
        let rows: Vec<PendingNoticeRow> = sqlx::query_as(
            "SELECT agent, topic, line, class, first_at, updated_at, carried_by, wake_tries
             FROM pending_notices
             WHERE ?1 IS NULL OR agent = ?1
             ORDER BY updated_at, topic",
        )
        .bind(agent.map(|id| id.to_string()))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.into_iter()
            .map(
                |(agent, topic, line, class, first_at, updated_at, carried_by, wake_tries)| {
                    Ok(PendingNotice {
                        agent: agent.parse().map_err(storage)?,
                        topic,
                        line,
                        class: class.parse::<NoticeClass>().map_err(storage)?,
                        first_at: time_from(&first_at)?,
                        updated_at: time_from(&updated_at)?,
                        carried_by: carried_by_from(carried_by),
                        wake_tries: wake_tries_from(wake_tries),
                    })
                },
            )
            .collect()
    }

    pub(super) async fn delete_pending_notice_impl(
        &self,
        notice: &PendingNotice,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "DELETE FROM pending_notices WHERE agent = ?1 AND topic = ?2 AND updated_at = ?3",
        )
        .bind(notice.agent.to_string())
        .bind(&notice.topic)
        .bind(notice.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn mark_notices_carried_impl(
        &self,
        agent: AgentId,
        versions: &[(String, DateTime<Utc>)],
        message: MessageId,
    ) -> Result<(), CoreError> {
        if versions.is_empty() {
            return Ok(());
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let message = message.to_string();
        let agent = agent.to_string();
        for (topic, updated_at) in versions {
            sqlx::query(
                "UPDATE pending_notices SET carried_by = ?1
                 WHERE agent = ?2 AND topic = ?3 AND updated_at = ?4",
            )
            .bind(&message)
            .bind(&agent)
            .bind(topic)
            .bind(updated_at.to_rfc3339())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        }
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn release_notice_carrier_impl(
        &self,
        message: MessageId,
    ) -> Result<(), CoreError> {
        sqlx::query("UPDATE pending_notices SET carried_by = NULL WHERE carried_by = ?1")
            .bind(message.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn settle_carried_notices_impl(
        &self,
        message: MessageId,
        success: bool,
    ) -> Result<(), CoreError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let message = message.to_string();
        let sql = if success {
            "DELETE FROM pending_notices WHERE carried_by = ?1"
        } else {
            "UPDATE pending_notices
             SET wake_tries = wake_tries + 1, carried_by = NULL
             WHERE carried_by = ?1"
        };
        sqlx::query(sql)
            .bind(message)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn release_stranded_notices_impl(
        &self,
        keep: &[MessageId],
    ) -> Result<(), CoreError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT agent, topic, carried_by FROM pending_notices WHERE carried_by IS NOT NULL",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(storage)?;
        for (agent, topic, carried) in rows {
            // A carrier that is not even a message id cannot be alive: release it too.
            if carried
                .parse::<MessageId>()
                .is_ok_and(|message| keep.contains(&message))
            {
                continue;
            }
            sqlx::query(
                "UPDATE pending_notices SET carried_by = NULL WHERE agent = ?1 AND topic = ?2",
            )
            .bind(agent)
            .bind(topic)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        }
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn insert_watch_impl(&self, watch: &Watch) -> Result<(), CoreError> {
        sqlx::query("INSERT INTO watches (id, owner, data) VALUES (?, ?, ?)")
            .bind(&watch.id)
            .bind(watch.owner.to_string())
            .bind(serde_json::to_string(watch).map_err(storage)?)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn list_watches_impl(
        &self,
        owner: Option<AgentId>,
    ) -> Result<Vec<Watch>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM watches WHERE ?1 IS NULL OR owner = ?1 ORDER BY id",
        )
        .bind(owner.map(|o| o.to_string()))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn delete_watch_impl(&self, id: &str) -> Result<(), CoreError> {
        let result = sqlx::query("DELETE FROM watches WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "watch",
                id: id.to_owned(),
            });
        }
        Ok(())
    }

    pub(super) async fn put_note_impl(&self, note: &Note) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO notes (scope, context_id, key, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(scope, context_id, key) DO UPDATE SET data = ?4",
        )
        .bind(scope_name(note.scope))
        .bind(note_context(note.scope, note.run_id, note.work_id))
        .bind(&note.key)
        .bind(serde_json::to_string(note).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_note_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        key: &str,
    ) -> Result<Option<Note>, CoreError> {
        let data: Option<String> = sqlx::query_scalar(
            "SELECT data FROM notes WHERE scope = ?1 AND context_id = ?2 AND key = ?3",
        )
        .bind(scope_name(scope))
        .bind(note_context(scope, run_id, work_id))
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        data.map(|d| serde_json::from_str(&d).map_err(storage))
            .transpose()
    }

    pub(super) async fn list_notes_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        prefix: &str,
    ) -> Result<Vec<Note>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM notes WHERE scope = ?1 AND (?4 OR context_id = ?2) AND substr(key, 1, length(?3)) = ?3 ORDER BY key",
        )
        .bind(scope_name(scope))
        .bind(note_context(scope, run_id, work_id))
        .bind(prefix)
        .bind(scope == NoteScope::Team && work_id.is_none())
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn delete_note_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        key: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM notes WHERE scope = ?1 AND context_id = ?2 AND key = ?3")
            .bind(scope_name(scope))
            .bind(note_context(scope, run_id, work_id))
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn put_human_item_impl(&self, item: &HumanItem) -> Result<(), CoreError> {
        let result = sqlx::query(
            "INSERT INTO human_items (id, status, created_at, run_id, data)
             SELECT ?1, ?2, ?3, ?4, ?5
             WHERE NOT EXISTS (SELECT 1 FROM approval_records WHERE card_id = ?1)
             ON CONFLICT(id) DO UPDATE SET status = ?2, run_id = ?4, data = ?5",
        )
        .bind(&item.id)
        .bind(item.status.sql_word())
        .bind(item.created_at.to_rfc3339())
        .bind(item.run_id.map(|id| id.to_string()))
        .bind(serde_json::to_string(item).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::Conflict(
                "approval cards are owned by their receipt".into(),
            ));
        }
        Ok(())
    }

    pub(super) async fn get_human_item_impl(&self, id: &str) -> Result<HumanItem, CoreError> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM human_items WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        match data {
            Some(d) => serde_json::from_str(&d).map_err(storage),
            None => Err(CoreError::NotFound {
                kind: "question",
                id: id.to_owned(),
            }),
        }
    }

    pub(super) async fn list_human_items_impl(
        &self,
        open_only: bool,
    ) -> Result<Vec<HumanItem>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM human_items WHERE ?1 = 0 OR status = 'open' ORDER BY created_at DESC LIMIT 500",
        )
        .bind(open_only)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }
}

impl SqliteStore {
    pub(super) async fn insert_approval_impl(
        &self,
        record: &ApprovalRecord,
        card: Option<&HumanItem>,
    ) -> Result<(), CoreError> {
        if record.card_id.as_deref() != card.map(|card| card.id.as_str())
            || card.is_some_and(|card| {
                card.action != Some(HumanAction::Approval)
                    || card.from != record.receipt.key().agent_id
                    || card.status != HumanItemStatus::Open
                    || card.timeout_at != record.deadline
                    || record.deadline.is_none()
                    || record.receipt.resolution().is_some()
            })
        {
            return Err(CoreError::Conflict(
                "invalid approval card projection".into(),
            ));
        }
        if card.is_none() && record.receipt.resolution().is_none() {
            return Err(CoreError::Conflict("pending approval has no card".into()));
        }
        let vendor_identity = record
            .vendor_request
            .as_ref()
            .map(|(request, turn)| {
                serde_json::to_string(&(
                    record.receipt.key().agent_id,
                    record.receipt.key().session_instance_id,
                    request,
                    turn,
                ))
            })
            .transpose()
            .map_err(storage)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        if let Some(identity) = &vendor_identity {
            let found: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM approval_records WHERE vendor_identity = ?)",
            )
            .bind(identity)
            .fetch_one(&mut *tx)
            .await
            .map_err(storage)?;
            if found {
                return Err(CoreError::Conflict(
                    "vendor approval request has already been recorded".into(),
                ));
            }
        }
        if let Some(card) = card {
            sqlx::query(
                "INSERT INTO human_items (id, status, created_at, run_id, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(&card.id)
            .bind(card.status.sql_word())
            .bind(card.created_at.to_rfc3339())
            .bind(card.run_id.map(|id| id.to_string()))
            .bind(serde_json::to_string(card).map_err(storage)?)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        }
        sqlx::query(
            "INSERT INTO approval_records (key, card_id, vendor_identity, pending, data) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(serde_json::to_string(record.receipt.key()).map_err(storage)?)
        .bind(&record.card_id)
        .bind(vendor_identity)
        .bind(record.receipt.resolution().is_none())
        .bind(serde_json::to_string(record).map_err(storage)?)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_approval_impl(
        &self,
        key: &ApprovalKey,
    ) -> Result<Option<ApprovalRecord>, CoreError> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM approval_records WHERE key = ?")
                .bind(serde_json::to_string(key).map_err(storage)?)
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        data.map(|data| serde_json::from_str(&data).map_err(storage))
            .transpose()
    }

    pub(super) async fn approval_for_card_impl(
        &self,
        id: &str,
    ) -> Result<Option<ApprovalRecord>, CoreError> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM approval_records WHERE card_id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        data.map(|data| serde_json::from_str(&data).map_err(storage))
            .transpose()
    }

    pub(super) async fn pending_approvals_impl(&self) -> Result<Vec<ApprovalRecord>, CoreError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT data FROM approval_records WHERE pending = 1")
                .fetch_all(&self.pool)
                .await
                .map_err(storage)?;
        rows.iter()
            .map(|data| serde_json::from_str(data).map_err(storage))
            .collect()
    }

    pub(super) async fn settle_approval_impl(
        &self,
        key: &ApprovalKey,
        requested: ApprovalResolution,
    ) -> Result<Option<ApprovalSettlement>, CoreError> {
        let encoded_key = serde_json::to_string(key).map_err(storage)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM approval_records WHERE key = ? AND pending = 1")
                .bind(&encoded_key)
                .fetch_optional(&mut *tx)
                .await
                .map_err(storage)?;
        let Some(data) = data else {
            return Ok(None);
        };
        let mut record: ApprovalRecord = serde_json::from_str(&data).map_err(storage)?;
        let card = if let Some(id) = &record.card_id {
            let data: Option<String> =
                sqlx::query_scalar("SELECT data FROM human_items WHERE id = ? AND status = 'open'")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(storage)?;
            data.map(|d| serde_json::from_str::<HumanItem>(&d).map_err(storage))
                .transpose()?
        } else {
            None
        };
        let now = Utc::now();
        let expiry = ApprovalResolution::Denied {
            reason: ApprovalDenialReason::Expired,
        };
        let resolution = if record.deadline.is_some_and(|deadline| deadline <= now) {
            expiry
        } else if requested == expiry {
            return Ok(None);
        } else if card.is_none() && matches!(requested, ApprovalResolution::Allowed { .. }) {
            ApprovalResolution::Denied {
                reason: ApprovalDenialReason::RecoveryUnavailable,
            }
        } else {
            requested
        };
        if record.receipt.record_resolution(key, resolution) != MergeResult::Applied {
            return Err(CoreError::Conflict("invalid approval resolution".into()));
        }
        let card = if let Some(mut card) = card {
            let (status, answer) = match resolution {
                ApprovalResolution::Allowed {
                    reason: ApprovalGrantReason::Human,
                    ..
                } => (HumanItemStatus::Answered, card.options.first().cloned()),
                ApprovalResolution::Denied {
                    reason: ApprovalDenialReason::Human,
                } => (HumanItemStatus::Answered, card.default.clone()),
                ApprovalResolution::Denied {
                    reason: ApprovalDenialReason::Expired,
                } => (HumanItemStatus::Defaulted, card.default.clone()),
                _ => (HumanItemStatus::Dismissed, None),
            };
            card.status = status;
            card.answer = answer;
            card.answered_at = Some(now);
            sqlx::query(
                "UPDATE human_items SET status = ?1, data = ?2 WHERE id = ?3 AND status = 'open'",
            )
            .bind(card.status.sql_word())
            .bind(serde_json::to_string(&card).map_err(storage)?)
            .bind(&card.id)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
            Some(card)
        } else {
            None
        };
        let result = sqlx::query(
            "UPDATE approval_records SET data = ?1, pending = 0 WHERE key = ?2 AND pending = 1",
        )
        .bind(serde_json::to_string(&record).map_err(storage)?)
        .bind(&encoded_key)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        if result.rows_affected() != 1 {
            return Err(CoreError::Conflict("approval was already resolved".into()));
        }
        tx.commit().await.map_err(storage)?;
        Ok(Some(ApprovalSettlement { record, card }))
    }

    pub(super) async fn record_approval_delivery_impl(
        &self,
        key: &ApprovalKey,
        delivery: ApprovalDelivery,
    ) -> Result<MergeResult, CoreError> {
        let encoded_key = serde_json::to_string(key).map_err(storage)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let data: String = sqlx::query_scalar("SELECT data FROM approval_records WHERE key = ?")
            .bind(&encoded_key)
            .fetch_one(&mut *tx)
            .await
            .map_err(storage)?;
        let mut record: ApprovalRecord = serde_json::from_str(&data).map_err(storage)?;
        let merged = record.receipt.record_delivery(key, delivery);
        if merged == MergeResult::Applied {
            sqlx::query("UPDATE approval_records SET data = ?1 WHERE key = ?2")
                .bind(serde_json::to_string(&record).map_err(storage)?)
                .bind(&encoded_key)
                .execute(&mut *tx)
                .await
                .map_err(storage)?;
        }
        tx.commit().await.map_err(storage)?;
        Ok(merged)
    }
}
