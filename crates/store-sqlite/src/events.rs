use std::collections::HashMap;

use chrono::{DateTime, Utc};
use crossagents_core::{AgentId, CoreError, EVENT_SCHEMA_VERSION, Event, EventKind, MessageId};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::{SqliteStore, storage, time_from};

fn event_from_row(row: &SqliteRow) -> Result<Event, CoreError> {
    let get = |col: &str| row.try_get::<String, _>(col).map_err(storage);
    let data: serde_json::Value = serde_json::from_str(&get("data")?).map_err(storage)?;
    let mut tagged = serde_json::json!({ "type": get("type")? });
    if !data.is_null() {
        tagged["data"] = data;
    }
    Ok(Event {
        seq: row.try_get::<i64, _>("seq").map_err(storage)? as u64,
        id: Uuid::parse_str(&get("id")?).map_err(storage)?,
        ts: time_from(&get("ts")?)?,
        schema: row.try_get::<i64, _>("schema").map_err(storage)? as u32,
        kind: serde_json::from_value(tagged).map_err(storage)?,
    })
}

impl SqliteStore {
    pub(super) async fn conversation_activity_impl(&self) -> Result<HashMap<AgentId, DateTime<Utc>>, CoreError> {
        // One end-of-index lookup per activity kind and agent. The stored clock is UTC RFC3339,
        // so the maximum timestamp also handles events committed out of timestamp order.
        let types = serde_json::to_string(EventKind::CONVERSATION_ACTIVITY_TYPES).map_err(storage)?;
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT a.id, (SELECT MAX((SELECT e.ts FROM events e
                WHERE e.agent_id = a.id AND e.type = kinds.value
                ORDER BY e.ts DESC LIMIT 1)) FROM json_each(?1) kinds)
             FROM agents a",
        )
        .bind(types)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.into_iter()
            .filter_map(|(id, ts)| ts.map(|ts| (id, ts)))
            .map(|(id, ts)| Ok((id.parse().map_err(storage)?, time_from(&ts)?)))
            .collect()
    }

    pub(super) async fn append_event_impl(&self, kind: EventKind) -> Result<Event, CoreError> {
        let id = Uuid::now_v7();
        let ts = Utc::now();
        let agent_id = kind.agent_id().map(|a| a.to_string());
        let message_id = match &kind {
            EventKind::AgentInput { message_id, .. } => Some(message_id.to_string()),
            _ => None,
        };
        let mut tagged = serde_json::to_value(&kind).map_err(storage)?;
        let data = tagged
            .get_mut("data")
            .map(serde_json::Value::take)
            .unwrap_or(serde_json::Value::Null);
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let seq: i64 = sqlx::query_scalar(
            "INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING seq",
        )
        .bind(id.to_string())
        .bind(ts.to_rfc3339())
        .bind(i64::from(EVENT_SCHEMA_VERSION))
        .bind(kind.type_name())
        .bind(data.to_string())
        .bind(&agent_id)
        .bind(&message_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(storage)?;
        if matches!(
            kind,
            EventKind::AgentInput { .. }
                | EventKind::AgentSteered { .. }
                | EventKind::AgentTurnCompleted { .. }
                | EventKind::AgentUpdated { .. }
        ) && let Some(ref agent_id) = agent_id
        {
            sqlx::query("UPDATE agents SET updated_at = ? WHERE id = ?")
                .bind(ts.to_rfc3339())
                .bind(agent_id)
                .execute(&mut *tx)
                .await
                .map_err(storage)?;
        }
        tx.commit().await.map_err(storage)?;
        Ok(Event {
            seq: seq as u64,
            id,
            ts,
            schema: EVENT_SCHEMA_VERSION,
            kind,
        })
    }

    pub(super) async fn latest_event_seq_impl(&self) -> Result<u64, CoreError> {
        let seq: Option<i64> = sqlx::query_scalar("SELECT MAX(seq) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(storage)?;
        Ok(seq.unwrap_or(0) as u64)
    }

    pub(super) async fn events_since_impl(
        &self,
        after: u64,
        limit: u32,
    ) -> Result<Vec<Event>, CoreError> {
        sqlx::query("SELECT * FROM events WHERE seq > ? ORDER BY seq LIMIT ?")
            .bind(after as i64)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .iter()
            .map(event_from_row)
            .collect()
    }

    pub(super) async fn find_message_impl(
        &self,
        id: MessageId,
    ) -> Result<Option<(Option<MessageId>, String)>, CoreError> {
        let row: Option<(Option<String>, String)> = sqlx::query_as(
            "SELECT json_extract(data, '$.thread'), json_extract(data, '$.text') FROM events
             WHERE type = 'agent.input' AND message_id = ?1
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        Ok(row.map(|(thread, text)| (thread.and_then(|t| t.parse().ok()), text)))
    }

    pub(super) async fn last_session_id_impl(
        &self,
        agent: AgentId,
    ) -> Result<Option<String>, CoreError> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT json_extract(data, '$.session_id') FROM events
             WHERE agent_id = ?1 AND type = 'agent.session_started'
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(agent.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        Ok(row.map(|(id,)| id))
    }

    pub(super) async fn agent_events_impl(
        &self,
        agent: AgentId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<Event>, CoreError> {
        sqlx::query("SELECT * FROM events WHERE agent_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3")
            .bind(agent.to_string())
            .bind(after as i64)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .iter()
            .map(event_from_row)
            .collect()
    }

    pub(super) async fn timeline_events_impl(
        &self,
        agent: AgentId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<Event>, CoreError> {
        sqlx::query(
            "SELECT * FROM events WHERE agent_id = ?1 AND seq > ?2
             UNION ALL
             SELECT * FROM events
             WHERE type IN ('run.created', 'run.status_changed', 'task.handed_off')
               AND (agent_id IS NULL OR agent_id != ?1)
               AND seq > ?2
             ORDER BY seq
             LIMIT ?3",
        )
        .bind(agent.to_string())
        .bind(after as i64)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .iter()
        .map(event_from_row)
        .collect()
    }
}
