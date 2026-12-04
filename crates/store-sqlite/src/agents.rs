use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use crossagents_core::{
    Agent, AgentClaim, AgentId, AgentStatus, ClaimRole, CoreError, NameSource, Run, RunId,
    SessionDomain, Task, TaskStatus, Work, WorkId,
};
use crossagents_core::store::{RosterSnapshot, SessionIdentity};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqlEnum, SqliteStore, enum_from, not_found, storage, time_from};

// Current workers (including an execution that finishes after a roster removal) are governed
// by the selected Work policy. The lead's permission and solo sessions remain independent.
// Expand the shared join into a SQL literal at compile time for both reads and writes.
macro_rules! work_permission_join {
    () => {
        "LEFT JOIN works w ON w.id = a.team_work_id
         AND json_extract(w.data, '$.lead') != a.id
         AND (EXISTS (SELECT 1 FROM json_each(w.data, '$.team') WHERE value = a.id)
              OR EXISTS (SELECT 1 FROM agent_claims c WHERE c.agent_id = a.id AND c.role != 'lead'))"
    };
}

fn agent_from_row(row: &SqliteRow) -> Result<Agent, CoreError> {
    let get = |col: &str| row.try_get::<String, _>(col).map_err(storage);
    let get_opt = |col: &str| row.try_get::<Option<String>, _>(col).map_err(storage);
    let created_at = time_from(&get("created_at")?)?;
    let updated_at = get_opt("updated_at")?
        .as_deref()
        .map(time_from)
        .transpose()?
        .unwrap_or(created_at);
    let mut agent = Agent {
        id: get("id")?.parse().map_err(storage)?,
        name: get("name")?,
        name_source: enum_from(&get("name_source")?)?,
        plugin: get("plugin")?,
        driver: get_opt("driver")?,
        model: get_opt("model")?,
        home: PathBuf::from(get("home")?),
        cwd: PathBuf::from(get("cwd")?),
        config: serde_json::from_str(&get("config")?).map_err(storage)?,
        status: enum_from(&get("status")?)?,
        created_at,
        updated_at,
        topic: get_opt("topic")?,
        archived_at: get_opt("archived_at")?
            .as_deref()
            .map(time_from)
            .transpose()?,
    };
    if let Some(permission) = get_opt("team_permission")? {
        let permission: crossagents_core::driver::TeamPermission =
            serde_json::from_value(serde_json::Value::String(permission)).map_err(storage)?;
        permission.apply(&mut agent);
    }
    Ok(agent)
}

fn claim_from_row(row: &SqliteRow) -> Result<AgentClaim, CoreError> {
    let get = |col: &str| row.try_get::<String, _>(col).map_err(storage);
    Ok(AgentClaim {
        agent_id: get("agent_id")?.parse().map_err(storage)?,
        run_id: get("run_id")?.parse().map_err(storage)?,
        task_id: row
            .try_get::<Option<String>, _>("task_id")
            .map_err(storage)?
            .map(|t| t.parse().map_err(storage))
            .transpose()?,
        role: enum_from(&get("role")?)?,
        fresh: row.try_get::<bool, _>("fresh").map_err(storage)?,
        since: time_from(&get("since")?)?,
    })
}

impl SqliteStore {
    /// Runs `sql` (`UPDATE agents SET <column> = ?1, updated_at = ?2 WHERE id = ?3`) for one agent.
    async fn update_column(
        &self,
        id: AgentId,
        sql: &'static str,
        value: Option<String>,
    ) -> Result<(), CoreError> {
        let result = sqlx::query(sql)
            .bind(value)
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    pub(super) async fn insert_agent_impl(&self, agent: &Agent, domain: SessionDomain) -> Result<(), CoreError> {
        let result = sqlx::query(
            "INSERT INTO agents (id, name, plugin, driver, model, cwd, config, status, created_at, updated_at, name_source, topic, archived_at, home, session_domain)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(agent.id.to_string())
        .bind(&agent.name)
        .bind(&agent.plugin)
        .bind(&agent.driver)
        .bind(&agent.model)
        .bind(agent.cwd.to_string_lossy().into_owned())
        .bind(serde_json::to_string(&agent.config).map_err(storage)?)
        .bind(agent.status.sql_word())
        .bind(agent.created_at.to_rfc3339())
        .bind(agent.updated_at.to_rfc3339())
        .bind(agent.name_source.sql_word())
        .bind(&agent.topic)
        .bind(agent.archived_at.map(|t| t.to_rfc3339()))
        .bind(agent.home().to_string_lossy().into_owned())
        .bind(domain.sql_word())
        .execute(&self.pool)
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(CoreError::Conflict(
                format!("agent name {:?} is already taken", agent.name),
            )),
            Err(e) => Err(storage(e)),
        }
    }

    pub(super) async fn session_domain_impl(&self, id: AgentId) -> Result<SessionDomain, CoreError> {
        let domain: String = sqlx::query_scalar("SELECT session_domain FROM agents WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .ok_or_else(|| not_found(id))?;
        enum_from(&domain)
    }

    pub(super) async fn team_work_impl(&self, id: AgentId) -> Result<Option<crossagents_core::WorkId>, CoreError> {
        let work: Option<String> = sqlx::query_scalar("SELECT team_work_id FROM agents WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .ok_or_else(|| not_found(id))?;
        work.map(|work| work.parse().map_err(storage)).transpose()
    }

    pub(super) async fn worker_session_permission_impl(&self, id: AgentId) -> Result<Option<crossagents_core::driver::WorkerSessionPermission>, CoreError> {
        let receipt: Option<String> = sqlx::query_scalar("SELECT worker_session_permission FROM agents WHERE id = ?")
            .bind(id.to_string()).fetch_optional(&self.pool).await.map_err(storage)?
            .ok_or_else(|| not_found(id))?;
        receipt.as_deref().map(serde_json::from_str).transpose().map_err(storage)
    }

    pub(super) async fn set_worker_session_permission_impl(&self, id: AgentId, permission: Option<crossagents_core::driver::WorkerSessionPermission>) -> Result<(), CoreError> {
        let receipt = permission.map(|permission| serde_json::to_string(&permission)).transpose().map_err(storage)?;
        self.update_column(id, "UPDATE agents SET worker_session_permission = ?1, updated_at = ?2 WHERE id = ?3", receipt).await
    }

    pub(super) async fn get_agent_impl(&self, id: AgentId) -> Result<Agent, CoreError> {
        let row = sqlx::query(concat!(
            "SELECT a.*, w.team_permission FROM agents a ",
            work_permission_join!(),
            " WHERE a.id = ?",
        ))
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        row.as_ref()
            .map(agent_from_row)
            .unwrap_or_else(|| Err(not_found(id)))
    }

    pub(super) async fn list_agents_impl(&self) -> Result<Vec<Agent>, CoreError> {
        sqlx::query(concat!(
            "SELECT a.*, w.team_permission FROM agents a ",
            work_permission_join!(),
            " ORDER BY a.name",
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?
        .iter()
        .map(agent_from_row)
        .collect()
    }

    pub(super) async fn roster_snapshot_impl(&self) -> Result<Vec<RosterSnapshot>, CoreError> {
        // The permission join, ownership and activity are read in the same SQL statement.
        // Per activity kind, read the end of the timestamp index, including out-of-order events.
        let types = serde_json::to_string(crossagents_core::EventKind::CONVERSATION_ACTIVITY_TYPES)
            .map_err(storage)?;
        let rows = sqlx::query(concat!(
            "SELECT a.*, w.team_permission, (SELECT MAX((SELECT e.ts FROM events e
                WHERE e.agent_id = a.id AND e.type = kinds.value
                ORDER BY e.ts DESC LIMIT 1)) FROM json_each(?1) kinds) AS last_activity_at
             FROM agents a ",
            work_permission_join!(),
            " ORDER BY a.name",
        ))
        .bind(types)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|row| {
                let domain: SessionDomain =
                    enum_from(&row.try_get::<String, _>("session_domain").map_err(storage)?)?;
                let work = row
                    .try_get::<Option<String>, _>("team_work_id")
                    .map_err(storage)?
                    .map(|id| id.parse().map_err(storage))
                    .transpose()?;
                let identity = match (domain, work) {
                    (SessionDomain::Solo, None) => SessionIdentity::Solo,
                    (SessionDomain::Team, work) => SessionIdentity::Team(work),
                    (SessionDomain::Solo, Some(_)) => {
                        return Err(storage("solo session has team ownership"));
                    }
                };
                let last_activity_at = row
                    .try_get::<Option<String>, _>("last_activity_at")
                    .map_err(storage)?
                    .as_deref()
                    .map(time_from)
                    .transpose()?;
                Ok(RosterSnapshot {
                    agent: agent_from_row(row)?,
                    identity,
                    last_activity_at,
                })
            })
            .collect()
    }

    pub(super) async fn delete_agent_impl(&self, id: AgentId) -> Result<(), CoreError> {
        let _sync_guard = self.search_sync.lock().await;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let id_str = id.to_string();
        let result = sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(&id_str)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.map_err(storage)?;
            return Err(not_found(id));
        }
        sqlx::query("DELETE FROM agent_claims WHERE agent_id = ?")
            .bind(&id_str)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM pending_notices WHERE agent = ?")
            .bind(&id_str)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query(
            "DELETE FROM session_search_fts WHERE id IN (SELECT id FROM session_search_docs WHERE agent_id = ?)",
        )
        .bind(&id_str)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        sqlx::query("DELETE FROM session_search_docs WHERE agent_id = ?")
            .bind(&id_str)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn claim_agent_impl(
        &self,
        claim: &AgentClaim,
    ) -> Result<Option<AgentClaim>, CoreError> {
        // Roster edits also take the SQLite write lock first. Admission, including the
        // explicit pending assignment, and the insertion therefore see one durable roster.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(storage)?;
        let identity: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT session_domain, team_work_id FROM agents WHERE id = ?",
        )
        .bind(claim.agent_id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?;
        let (domain, owner) = identity.ok_or_else(|| not_found(claim.agent_id))?;
        if enum_from::<SessionDomain>(&domain)? != SessionDomain::Team {
            return Err(CoreError::Conflict("solo sessions cannot hold execution claims".into()));
        }

        if let Some(row) = sqlx::query("SELECT * FROM agent_claims WHERE agent_id = ?")
            .bind(claim.agent_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage)?
        {
            // An existing claim remains valid when its worker is removed.
            let holder = claim_from_row(&row)?;
            tx.commit().await.map_err(storage)?;
            return Ok(Some(holder));
        }

        let run_data: Option<String> = sqlx::query_scalar("SELECT data FROM runs WHERE id = ?")
            .bind(claim.run_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage)?;
        let run: Option<Run> = run_data.as_deref().map(serde_json::from_str).transpose().map_err(storage)?;
        let owner: Option<WorkId> = owner.as_deref().map(str::parse).transpose().map_err(storage)?;
        let work_id = match &run {
            Some(run) => run.work_id,
            // The lead is claimed while its new checkout is prepared, before the run
            // exists. An already owned lead must still be the Work's lead.
            None if claim.role == ClaimRole::Lead => owner,
            None => None,
        };
        let denied = || CoreError::Conflict("session is no longer on this run's team".into());
        if owner != work_id {
            return Err(denied());
        }
        if let Some(work_id) = work_id {
            let data: Option<String> = sqlx::query_scalar(
                "SELECT data FROM works WHERE id = ? AND archived_at IS NULL",
            )
            .bind(work_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage)?;
            let work: Work = serde_json::from_str(&data.ok_or_else(denied)?).map_err(storage)?;
            let eligible = |id| {
                work.team.contains(&id)
                    || (id == work.lead && run.as_ref().is_none_or(|run| run.planner == id))
            };
            if !eligible(claim.agent_id)
                || (run.is_none() && claim.agent_id != work.lead)
            {
                return Err(denied());
            }
            // Quota routing can take a different teammate. An explicit pending assignment
            // removed during routing must still wait for its issuer to reassign it.
            if claim.role == ClaimRole::Worker && let Some(task_id) = claim.task_id {
                let data: Option<String> = sqlx::query_scalar(
                    "SELECT data FROM tasks WHERE id = ? AND run_id = ?",
                )
                .bind(task_id.to_string())
                .bind(claim.run_id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(storage)?;
                if let Some(data) = data {
                    let task: Task = serde_json::from_str(&data).map_err(storage)?;
                    if task.status == TaskStatus::Pending
                        && task.worker_template.is_some_and(|id| !eligible(id))
                    {
                        return Err(CoreError::Conflict(
                            "the explicitly assigned teammate is no longer on this run's team; task_assign it to someone else".into(),
                        ));
                    }
                }
            }
        }
        sqlx::query(
            "INSERT INTO agent_claims (agent_id, run_id, task_id, role, fresh, since)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(claim.agent_id.to_string())
        .bind(claim.run_id.to_string())
        .bind(claim.task_id.map(|t| t.to_string()))
        .bind(claim.role.sql_word())
        .bind(claim.fresh)
        .bind(claim.since.to_rfc3339())
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(None)
    }

    pub(super) async fn release_agent_impl(
        &self,
        agent: AgentId,
        run: RunId,
    ) -> Result<bool, CoreError> {
        let result = sqlx::query("DELETE FROM agent_claims WHERE agent_id = ? AND run_id = ?")
            .bind(agent.to_string())
            .bind(run.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(result.rows_affected() > 0)
    }

    pub(super) async fn claim_of_impl(
        &self,
        agent: AgentId,
    ) -> Result<Option<AgentClaim>, CoreError> {
        sqlx::query("SELECT * FROM agent_claims WHERE agent_id = ?")
            .bind(agent.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .as_ref()
            .map(claim_from_row)
            .transpose()
    }

    pub(super) async fn list_claims_impl(
        &self,
        run: Option<RunId>,
    ) -> Result<Vec<AgentClaim>, CoreError> {
        let rows = match run {
            Some(run) => {
                sqlx::query("SELECT * FROM agent_claims WHERE run_id = ? ORDER BY since, agent_id")
                    .bind(run.to_string())
                    .fetch_all(&self.pool)
                    .await
            }
            None => {
                sqlx::query("SELECT * FROM agent_claims ORDER BY since, agent_id")
                    .fetch_all(&self.pool)
                    .await
            }
        }
        .map_err(storage)?;
        rows.iter().map(claim_from_row).collect()
    }

    pub(super) async fn rename_agent_impl(
        &self,
        id: AgentId,
        name: &str,
        source: NameSource,
    ) -> Result<(), CoreError> {
        let result = sqlx::query(
            "UPDATE agents SET name = ?, name_source = ?, updated_at = ? WHERE id = ?",
        )
        .bind(name)
        .bind(source.sql_word())
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(&self.pool)
        .await;
        match result {
            Ok(r) if r.rows_affected() == 0 => Err(not_found(id)),
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(CoreError::Conflict(
                format!("agent name {name:?} is already taken"),
            )),
            Err(e) => Err(storage(e)),
        }
    }

    pub(super) async fn update_agent_topic_impl(
        &self,
        id: AgentId,
        topic: Option<&str>,
    ) -> Result<(), CoreError> {
        self.update_column(
            id,
            "UPDATE agents SET topic = ?1, updated_at = ?2 WHERE id = ?3",
            topic.map(str::to_owned),
        )
        .await
    }

    pub(super) async fn set_agent_archived_impl(
        &self,
        id: AgentId,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), CoreError> {
        self.update_column(
            id,
            "UPDATE agents SET archived_at = ?1, updated_at = ?2 WHERE id = ?3",
            at.map(|t| t.to_rfc3339()),
        )
        .await
    }

    pub(super) async fn update_agent_model_impl(
        &self,
        id: AgentId,
        model: Option<&str>,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET model = ?, updated_at = ? WHERE id = ?")
            .bind(model)
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    pub(super) async fn update_agent_cwd_impl(
        &self,
        id: AgentId,
        cwd: &Path,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET cwd = ?, updated_at = ? WHERE id = ?")
            .bind(cwd.to_string_lossy().into_owned())
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    pub(super) async fn update_agent_config_impl(
        &self,
        id: AgentId,
        config: &serde_json::Value,
    ) -> Result<(), CoreError> {
        // A snapshot read may contain the projected Work choice. Never persist that copy,
        // even when an unrelated settings update races the user's shared selection.
        let result = sqlx::query(concat!(
            "UPDATE agents SET config = CASE WHEN EXISTS (SELECT 1 FROM agents a ",
            work_permission_join!(),
            " WHERE a.id = ?3 AND w.team_permission IS NOT NULL
            ) THEN json_remove(?1, '$.permission') ELSE ?1 END, updated_at = ?2 WHERE id = ?3",
        ))
        .bind(serde_json::to_string(config).map_err(storage)?)
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    pub(super) async fn update_agent_status_impl(
        &self,
        id: AgentId,
        status: AgentStatus,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET status = ?, updated_at = ? WHERE id = ?")
            .bind(status.sql_word())
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }
}
