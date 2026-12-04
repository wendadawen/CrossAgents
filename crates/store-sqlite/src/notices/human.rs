use chrono::Utc;
use crossagents_core::{CoreError, HumanItem};
use crossagents_core::human::{ApprovalRecord, ApprovalSettlement, HumanAction, HumanItemStatus};
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalDenialReason, ApprovalGrantReason, ApprovalKey, ApprovalResolution,
    MergeResult,
};

use crate::{SqlEnum, SqliteStore, storage};

impl SqliteStore {
    pub(crate) async fn put_human_item_impl(&self, item: &HumanItem) -> Result<(), CoreError> {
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

    pub(crate) async fn get_human_item_impl(&self, id: &str) -> Result<HumanItem, CoreError> {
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

    pub(crate) async fn list_human_items_impl(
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
    pub(crate) async fn insert_approval_impl(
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

    pub(crate) async fn get_approval_impl(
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

    pub(crate) async fn approval_for_card_impl(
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

    pub(crate) async fn pending_approvals_impl(&self) -> Result<Vec<ApprovalRecord>, CoreError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT data FROM approval_records WHERE pending = 1")
                .fetch_all(&self.pool)
                .await
                .map_err(storage)?;
        rows.iter()
            .map(|data| serde_json::from_str(data).map_err(storage))
            .collect()
    }

    pub(crate) async fn settle_approval_impl(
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

    pub(crate) async fn record_approval_delivery_impl(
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
