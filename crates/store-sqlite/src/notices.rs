use chrono::{DateTime, Utc};
use crossagents_core::{
    AgentId, CoreError, HumanItem, MessageId, Note, NoteScope, NoticeClass, PendingNotice,
    Reminder, RunId, Watch,
};

use crate::{SqlEnum, SqliteStore, storage, time_from};

fn carried_by_from(value: Option<String>) -> Option<MessageId> {
    value.and_then(|text| text.parse().ok())
}

fn wake_tries_from(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn note_context(scope: NoteScope, run: Option<RunId>, work: Option<crossagents_core::WorkId>) -> String {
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
        sqlx::query(
            "INSERT INTO human_items (id, status, created_at, run_id, data) VALUES (?1, ?2, ?3, ?4, ?5)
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
