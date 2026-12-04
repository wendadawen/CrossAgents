use crate::{SqliteStore, storage};
use async_trait::async_trait;
use crossagents_core::CoreError;
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceipt, HostReceiptKind, HostSource,
    HostUnknownBoundary,
};
use sqlx::Row;

impl SqliteStore {
    /// Read the recorded transport evidence for one physical host. This is independent
    /// of the logical session and contains no output bytes or vendor execution details.
    pub async fn host_delivery_receipts(
        &self,
        source: &HostSource,
    ) -> Result<Vec<HostReceipt>, CoreError> {
        let rows = sqlx::query("SELECT first_seq, last_seq, evidence FROM host_delivery_receipts WHERE host_id = ? AND host_started_at = ? ORDER BY first_seq")
            .bind(&source.id)
            .bind(source.started_at.to_rfc3339())
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                let evidence: String = row.try_get("evidence").map_err(storage)?;
                let kind =
                    serde_json::from_value(serde_json::Value::String(evidence)).map_err(storage)?;
                Ok(HostReceipt {
                    source: source.clone(),
                    first: row.try_get::<i64, _>("first_seq").map_err(storage)? as u64,
                    last: row.try_get::<i64, _>("last_seq").map_err(storage)? as u64,
                    kind,
                })
            })
            .collect()
    }

    /// Host cursors whose opaque output was suppressed after an earlier claim.
    pub async fn host_suppressed_replays(
        &self,
        source: &HostSource,
    ) -> Result<Vec<HostCursor>, CoreError> {
        let seqs: Vec<i64> = sqlx::query_scalar("SELECT seq FROM host_delivery_suppressed_replays WHERE host_id = ? AND host_started_at = ? ORDER BY seq")
            .bind(&source.id)
            .bind(source.started_at.to_rfc3339())
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
        Ok(seqs
            .into_iter()
            .map(|seq| HostCursor {
                source: source.clone(),
                seq: seq as u64,
            })
            .collect())
    }

    /// Unbounded uncertainty observed on this source. These are never ACK receipts.
    pub async fn host_unknown_boundaries(
        &self,
        source: &HostSource,
    ) -> Result<Vec<HostUnknownBoundary>, CoreError> {
        let rows = sqlx::query("SELECT frontier, kind FROM host_delivery_unknown_boundaries WHERE host_id = ? AND host_started_at = ? ORDER BY frontier, kind")
            .bind(&source.id)
            .bind(source.started_at.to_rfc3339())
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                let kind: String = row.try_get("kind").map_err(storage)?;
                Ok(HostUnknownBoundary {
                    source: source.clone(),
                    frontier: row.try_get::<i64, _>("frontier").map_err(storage)? as u64,
                    kind: serde_json::from_value(serde_json::Value::String(kind))
                        .map_err(storage)?,
                })
            })
            .collect()
    }
}

#[async_trait]
impl HostCommitJournal for SqliteStore {
    async fn frontier(&self, source: &HostSource) -> Result<u64, CoreError> {
        let last: i64 = sqlx::query_scalar("SELECT COALESCE((SELECT last_seq FROM host_delivery_receipts WHERE host_id = ? AND host_started_at = ? ORDER BY first_seq DESC LIMIT 1), 0)")
            .bind(&source.id)
            .bind(source.started_at.to_rfc3339())
            .fetch_one(&self.pool)
            .await
            .map_err(storage)?;
        Ok(last as u64)
    }

    async fn commit(&self, receipt: &HostReceipt) -> Result<HostCommit, CoreError> {
        let first = i64::try_from(receipt.first).map_err(storage)?;
        let last = i64::try_from(receipt.last).map_err(storage)?;
        if first <= 0
            || last < first
            || (matches!(
                receipt.kind,
                HostReceiptKind::DeliveryUnknown
                    | HostReceiptKind::SourceReadUnknown
                    | HostReceiptKind::DrainUnknown
            ) && first != last)
        {
            return Err(CoreError::Storage(
                "invalid runtime host receipt range".into(),
            ));
        }
        let source = &receipt.source;
        let started = source.started_at.to_rfc3339();
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let frontier: i64 = sqlx::query_scalar("SELECT COALESCE((SELECT last_seq FROM host_delivery_receipts WHERE host_id = ? AND host_started_at = ? ORDER BY first_seq DESC LIMIT 1), 0)")
            .bind(&source.id)
            .bind(&started)
            .fetch_one(&mut *tx)
            .await
            .map_err(storage)?;
        if last <= frontier {
            tx.rollback().await.map_err(storage)?;
            return Ok(HostCommit::PreviouslyRecorded);
        }
        if frontier.checked_add(1) != Some(first) {
            return Err(CoreError::Storage(
                "runtime host receipt would leave an unrecorded gap or overlap".into(),
            ));
        }
        let evidence = serde_json::to_value(receipt.kind).map_err(storage)?;
        let evidence = evidence
            .as_str()
            .ok_or_else(|| CoreError::Storage("invalid runtime host evidence".into()))?;
        sqlx::query("INSERT INTO host_delivery_receipts (host_id, host_started_at, first_seq, last_seq, evidence) VALUES (?, ?, ?, ?, ?)")
            .bind(&source.id)
            .bind(&started)
            .bind(first)
            .bind(last)
            .bind(evidence)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(HostCommit::Recorded)
    }

    async fn record_suppressed_replay(&self, cursor: &HostCursor) -> Result<(), CoreError> {
        let seq = i64::try_from(cursor.seq).map_err(storage)?;
        let source = &cursor.source;
        let started = source.started_at.to_rfc3339();
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let claimed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM host_delivery_receipts WHERE host_id = ? AND host_started_at = ? AND first_seq <= ? AND last_seq >= ?)")
            .bind(&source.id)
            .bind(&started)
            .bind(seq)
            .bind(seq)
            .fetch_one(&mut *tx)
            .await
            .map_err(storage)?;
        if !claimed {
            return Err(CoreError::Storage(
                "suppressed runtime host replay has no durable receipt".into(),
            ));
        }
        sqlx::query("INSERT OR IGNORE INTO host_delivery_suppressed_replays (host_id, host_started_at, seq) VALUES (?, ?, ?)")
            .bind(&source.id)
            .bind(&started)
            .bind(seq)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)
    }

    async fn record_unknown_boundary(
        &self,
        boundary: &HostUnknownBoundary,
    ) -> Result<(), CoreError> {
        let frontier = i64::try_from(boundary.frontier).map_err(storage)?;
        if boundary.frontier > self.frontier(&boundary.source).await? {
            return Err(CoreError::Storage(
                "runtime host unknown boundary exceeds the durable receipt frontier".into(),
            ));
        }
        let kind = serde_json::to_value(boundary.kind).map_err(storage)?;
        let kind = kind
            .as_str()
            .ok_or_else(|| CoreError::Storage("invalid runtime host boundary kind".into()))?;
        sqlx::query("INSERT OR IGNORE INTO host_delivery_unknown_boundaries (host_id, host_started_at, frontier, kind) VALUES (?, ?, ?, ?)")
            .bind(&boundary.source.id)
            .bind(boundary.source.started_at.to_rfc3339())
            .bind(frontier)
            .bind(kind)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }
}
