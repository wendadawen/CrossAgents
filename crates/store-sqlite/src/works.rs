use std::path::Path;

use chrono::{DateTime, Utc};
use crossagents_core::{CoreError, Run, RunHistory, RunId, Task, TaskId, Work, WorkId};

use crate::{SqlEnum, SqliteStore, storage, time_from};

fn work_from_row(data: &str, archived_at: Option<&str>) -> Result<Work, CoreError> {
    let mut work: Work = serde_json::from_str(data).map_err(storage)?;
    work.archived_at = archived_at.map(time_from).transpose()?;
    Ok(work)
}

/// Reserve membership and write the group in one transaction. A previously owned session
/// can return to its own roster but cannot be transferred to a different group.
async fn own_members(tx: &mut sqlx::SqliteConnection, work: &Work, previous: Option<&Work>) -> Result<(), CoreError> {
    for agent in std::iter::once(work.lead).chain(work.team.iter().copied()) {
        if previous.is_some_and(|old| old.lead == agent || old.team.contains(&agent)) {
            continue;
        }
        let result = sqlx::query(
            "UPDATE agents SET team_work_id = ?1 WHERE id = ?2 AND session_domain = 'team'
             AND (team_work_id IS NULL OR team_work_id = ?1)",
        )
        .bind(work.id.to_string())
        .bind(agent.to_string())
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        if result.rows_affected() != 1 {
            return Err(CoreError::Conflict(format!(
                "session {agent} does not belong to work group {}", work.id
            )));
        }
    }
    Ok(())
}

/// Once a group has a choice, its workers have a single persisted permission source.
async fn clear_member_permissions(tx: &mut sqlx::SqliteConnection, work: &Work) -> Result<(), CoreError> {
    if work.team_permission.is_some() {
        for id in &work.team {
            if *id == work.lead {
                continue;
            }
            sqlx::query("UPDATE agents SET config = json_remove(config, '$.permission') WHERE id = ? AND team_work_id = ?")
                .bind(id.to_string())
                .bind(work.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(storage)?;
        }
    }
    Ok(())
}

impl SqliteStore {
    pub(super) async fn insert_work_impl(&self, work: &Work) -> Result<(), CoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(storage)?;
        own_members(&mut tx, work, None).await?;
        clear_member_permissions(&mut tx, work).await?;
        sqlx::query(
            "INSERT INTO works (id, created_at, updated_at, archived_at, data) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(work.id.to_string())
        .bind(work.created_at.to_rfc3339())
        .bind(work.updated_at.to_rfc3339())
        .bind(work.archived_at.map(|t| t.to_rfc3339()))
        .bind(serde_json::to_string(work).map_err(storage)?)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_work_impl(&self, id: WorkId) -> Result<Work, CoreError> {
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT data, archived_at FROM works WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(storage)?;
        let (data, archived_at) = row.ok_or_else(|| CoreError::NotFound {
            kind: "work",
            id: id.to_string(),
        })?;
        work_from_row(&data, archived_at.as_deref())
    }

    pub(super) async fn list_works_impl(&self) -> Result<Vec<Work>, CoreError> {
        let rows: Vec<(String, Option<String>)> =
            sqlx::query_as("SELECT data, archived_at FROM works ORDER BY updated_at DESC, id DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(storage)?;
        rows.iter()
            .map(|(d, archived_at)| work_from_row(d, archived_at.as_deref()))
            .collect()
    }

    pub(super) async fn update_work_impl(&self, work: &Work) -> Result<(), CoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(storage)?;
        let old: Option<String> = sqlx::query_scalar("SELECT data FROM works WHERE id = ?")
            .bind(work.id.to_string()).fetch_optional(&mut *tx).await.map_err(storage)?;
        let previous: Option<Work> = old.as_deref().map(serde_json::from_str).transpose().map_err(storage)?;
        own_members(&mut tx, work, previous.as_ref()).await?;
        clear_member_permissions(&mut tx, work).await?;
        let result = sqlx::query(
            "UPDATE works SET updated_at = ?, archived_at = ?, data = ? WHERE id = ?",
        )
        .bind(work.updated_at.to_rfc3339())
        .bind(work.archived_at.map(|t| t.to_rfc3339()))
        .bind(serde_json::to_string(work).map_err(storage)?)
        .bind(work.id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "work",
                id: work.id.to_string(),
            });
        }
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn archive_work_impl(
        &self,
        id: WorkId,
        archived_at: Option<DateTime<Utc>>,
    ) -> Result<Work, CoreError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM works WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage)?;
        let data = data.ok_or_else(|| CoreError::NotFound {
            kind: "work",
            id: id.to_string(),
        })?;
        let mut work: Work = serde_json::from_str(&data).map_err(storage)?;
        work.archived_at = archived_at;
        work.updated_at = Utc::now();
        sqlx::query("UPDATE works SET updated_at = ?, archived_at = ?, data = ? WHERE id = ?")
            .bind(work.updated_at.to_rfc3339())
            .bind(work.archived_at.map(|t| t.to_rfc3339()))
            .bind(serde_json::to_string(&work).map_err(storage)?)
            .bind(work.id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(work)
    }

    pub(super) async fn insert_run_impl(&self, run: &Run) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO runs (id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(run.id.to_string())
        .bind(run.status.sql_word())
        .bind(run.created_at.to_rfc3339())
        .bind(run.updated_at.to_rfc3339())
        .bind(serde_json::to_string(run).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_run_impl(&self, id: RunId) -> Result<Run, CoreError> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM runs WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        let data = data.ok_or_else(|| CoreError::NotFound {
            kind: "run",
            id: id.to_string(),
        })?;
        serde_json::from_str(&data).map_err(storage)
    }

    pub(super) async fn list_runs_impl(&self) -> Result<Vec<Run>, CoreError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT data FROM runs ORDER BY created_at DESC, id DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn update_run_impl(&self, run: &Run) -> Result<(), CoreError> {
        let result =
            sqlx::query("UPDATE runs SET status = ?, updated_at = ?, data = ? WHERE id = ?")
                .bind(run.status.sql_word())
                .bind(run.updated_at.to_rfc3339())
                .bind(serde_json::to_string(run).map_err(storage)?)
                .bind(run.id.to_string())
                .execute(&self.pool)
                .await
                .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "run",
                id: run.id.to_string(),
            });
        }
        Ok(())
    }

    /// Deletes the run, its tasks, and the human items and notes that name it, in one
    /// transaction. Its `run_history` row stays, marked deleted: the
    /// workspace's history outlives the run. `tasks` are deleted explicitly rather than by
    /// `ON DELETE CASCADE`: a connection need not have `foreign_keys` on. Events stay.
    pub(super) async fn delete_run_impl(&self, id: RunId) -> Result<(), CoreError> {
        // Takes the write lock first: a deferred transaction that reads and then writes is
        // refused outright (SQLITE_BUSY_SNAPSHOT) when another connection wrote in between,
        // as an agent let go just before the delete does.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM runs WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage)?;
        if exists.is_none() {
            return Err(CoreError::NotFound {
                kind: "run",
                id: id.to_string(),
            });
        }
        sqlx::query("DELETE FROM human_items WHERE run_id = ?1")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        // Team notes belong to the work group and survive a round's deletion.
        sqlx::query("DELETE FROM notes WHERE scope = 'run' AND context_id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        // The run's own claims; another run's on the same agents are not touched.
        sqlx::query("DELETE FROM agent_claims WHERE run_id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM tasks WHERE run_id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        // What the run did in its workspace stays, marked as a run that is gone.
        sqlx::query("UPDATE run_history SET deleted = 1 WHERE run_id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM runs WHERE id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn upsert_run_history_impl(
        &self,
        history: &RunHistory,
    ) -> Result<(), CoreError> {
        // The deleted flag is the store's, not the record's: a later write never brings a
        // deleted run back. `ended_at` keeps the first time the run ended.
        sqlx::query(
            "INSERT INTO run_history (run_id, work_id, repo, status, deleted, created_at, ended_at, data)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(run_id) DO UPDATE SET
                 work_id = excluded.work_id,
                 repo = excluded.repo,
                 status = excluded.status,
                 created_at = excluded.created_at,
                 ended_at = COALESCE(run_history.ended_at, excluded.ended_at),
                 data = excluded.data",
        )
        .bind(history.run_id.to_string())
        .bind(history.work_id.map(|id| id.to_string()))
        .bind(history.repo.to_string_lossy().into_owned())
        .bind(history.status.sql_word())
        .bind(i64::from(history.deleted))
        .bind(history.created_at.to_rfc3339())
        .bind(history.ended_at.map(|t| t.to_rfc3339()))
        .bind(serde_json::to_string(history).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn list_run_history_impl(
        &self,
        repo: Option<&Path>,
    ) -> Result<Vec<RunHistory>, CoreError> {
        let rows: Vec<(String, i64, Option<String>)> = match repo {
            Some(repo) => {
                sqlx::query_as(
                    "SELECT data, deleted, ended_at FROM run_history WHERE repo = ?
                     ORDER BY created_at DESC, run_id DESC",
                )
                .bind(repo.to_string_lossy().into_owned())
                .fetch_all(&self.pool)
                .await
            }
            None => {
                sqlx::query_as(
                    "SELECT data, deleted, ended_at FROM run_history
                     ORDER BY created_at DESC, run_id DESC",
                )
                .fetch_all(&self.pool)
                .await
            }
        }
        .map_err(storage)?;
        // The columns, not the JSON, say whether the run is gone and when it first ended:
        // later writes leave both alone.
        rows.iter()
            .map(|(data, deleted, ended_at)| {
                let mut history: RunHistory = serde_json::from_str(data).map_err(storage)?;
                history.deleted = *deleted != 0;
                history.ended_at = match ended_at {
                    Some(ended) => Some(time_from(ended)?),
                    None => None,
                };
                Ok(history)
            })
            .collect()
    }

    pub(super) async fn insert_task_impl(&self, task: &Task) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO tasks (id, run_id, status, created_at, updated_at, data)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(task.id.to_string())
        .bind(task.run_id.to_string())
        .bind(task.status.sql_word())
        .bind(task.created_at.to_rfc3339())
        .bind(task.updated_at.to_rfc3339())
        .bind(serde_json::to_string(task).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_task_impl(&self, id: TaskId) -> Result<Task, CoreError> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM tasks WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        let data = data.ok_or_else(|| CoreError::NotFound {
            kind: "task",
            id: id.to_string(),
        })?;
        serde_json::from_str(&data).map_err(storage)
    }

    pub(super) async fn list_tasks_impl(&self, run_id: RunId) -> Result<Vec<Task>, CoreError> {
        // Ids are UUID v7, so ordering by id is creation order.
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT data FROM tasks WHERE run_id = ? ORDER BY id")
                .bind(run_id.to_string())
                .fetch_all(&self.pool)
                .await
                .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn update_task_impl(&self, task: &Task) -> Result<(), CoreError> {
        let result =
            sqlx::query("UPDATE tasks SET status = ?, updated_at = ?, data = ? WHERE id = ?")
                .bind(task.status.sql_word())
                .bind(task.updated_at.to_rfc3339())
                .bind(serde_json::to_string(task).map_err(storage)?)
                .bind(task.id.to_string())
                .execute(&self.pool)
                .await
                .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "task",
                id: task.id.to_string(),
            });
        }
        Ok(())
    }
}
