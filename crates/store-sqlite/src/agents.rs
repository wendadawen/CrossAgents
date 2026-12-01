use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use crossagents_core::{
    Agent, AgentClaim, AgentId, AgentKey, AgentProfile, AgentStatus, CoreError, NameSource, RunId,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteStore, enum_from, enum_str, not_found, storage, time_from};

fn agent_from_row(row: &SqliteRow) -> Result<Agent, CoreError> {
    let get = |col: &str| row.try_get::<String, _>(col).map_err(storage);
    let get_opt = |col: &str| row.try_get::<Option<String>, _>(col).map_err(storage);
    let created_at = time_from(&get("created_at")?)?;
    let updated_at = get_opt("updated_at")?
        .as_deref()
        .map(time_from)
        .transpose()?
        .unwrap_or(created_at);
    Ok(Agent {
        id: get("id")?.parse().map_err(storage)?,
        name: get("name")?,
        name_source: enum_from(&get("name_source")?)?,
        plugin: get("plugin")?,
        driver: get_opt("driver")?,
        model: get_opt("model")?,
        role: enum_from(&get("role")?)?,
        home: PathBuf::from(get("home")?),
        cwd: PathBuf::from(get("cwd")?),
        config: serde_json::from_str(&get("config")?).map_err(storage)?,
        status: enum_from(&get("status")?)?,
        created_at,
        updated_at,
        profile: serde_json::from_str(&get("profile")?).map_err(storage)?,
        topic: get_opt("topic")?,
        archived_at: get_opt("archived_at")?
            .as_deref()
            .map(time_from)
            .transpose()?,
        // NULL: the hub's built-in node.
        node: get_opt("node")?,
    })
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
            return Err(not_found(&AgentKey::Id(id)));
        }
        Ok(())
    }

    pub(super) async fn insert_agent_impl(&self, agent: &Agent) -> Result<(), CoreError> {
        let result = sqlx::query(
            "INSERT INTO agents (id, name, plugin, driver, model, role, cwd, config, status, created_at, updated_at, profile, name_source, topic, archived_at, home, node)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(agent.id.to_string())
        .bind(&agent.name)
        .bind(&agent.plugin)
        .bind(&agent.driver)
        .bind(&agent.model)
        .bind(enum_str(&agent.role)?)
        .bind(agent.cwd.to_string_lossy().into_owned())
        .bind(serde_json::to_string(&agent.config).map_err(storage)?)
        .bind(enum_str(&agent.status)?)
        .bind(agent.created_at.to_rfc3339())
        .bind(agent.updated_at.to_rfc3339())
        .bind(serde_json::to_string(&agent.profile).map_err(storage)?)
        .bind(enum_str(&agent.name_source)?)
        .bind(&agent.topic)
        .bind(agent.archived_at.map(|t| t.to_rfc3339()))
        .bind(agent.home().to_string_lossy().into_owned())
        .bind(&agent.node)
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

    pub(super) async fn get_agent_impl(&self, key: &AgentKey) -> Result<Agent, CoreError> {
        let query = match key {
            AgentKey::Id(id) => {
                sqlx::query("SELECT * FROM agents WHERE id = ?").bind(id.to_string())
            }
            AgentKey::Name(name) => {
                sqlx::query("SELECT * FROM agents WHERE name = ? COLLATE NOCASE").bind(name.clone())
            }
        };
        let row = query.fetch_optional(&self.pool).await.map_err(storage)?;
        row.as_ref()
            .map(agent_from_row)
            .unwrap_or_else(|| Err(not_found(key)))
    }

    pub(super) async fn list_agents_impl(&self) -> Result<Vec<Agent>, CoreError> {
        sqlx::query("SELECT * FROM agents ORDER BY name")
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .iter()
            .map(agent_from_row)
            .collect()
    }

    pub(super) async fn delete_agent_impl(&self, id: AgentId) -> Result<(), CoreError> {
        let result = sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(&AgentKey::Id(id)));
        }
        sqlx::query("DELETE FROM agent_claims WHERE agent_id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM pending_notices WHERE agent = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        sqlx::query(
            "DELETE FROM session_search_fts WHERE id IN (SELECT id FROM session_search_docs WHERE agent_id = ?)",
        )
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        sqlx::query("DELETE FROM session_search_docs WHERE agent_id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn update_agent_home_impl(
        &self,
        id: AgentId,
        home: &Path,
    ) -> Result<(), CoreError> {
        self.update_column(
            id,
            "UPDATE agents SET home = ?1, updated_at = ?2 WHERE id = ?3",
            Some(home.to_string_lossy().into_owned()),
        )
        .await
    }

    pub(super) async fn claim_agent_impl(
        &self,
        claim: &AgentClaim,
    ) -> Result<Option<AgentClaim>, CoreError> {
        // One statement: the primary key decides between two runs taking the agent at once.
        let result = sqlx::query(
            "INSERT INTO agent_claims (agent_id, run_id, task_id, role, fresh, since)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(claim.agent_id.to_string())
        .bind(claim.run_id.to_string())
        .bind(claim.task_id.map(|t| t.to_string()))
        .bind(enum_str(&claim.role)?)
        .bind(claim.fresh)
        .bind(claim.since.to_rfc3339())
        .execute(&self.pool)
        .await;
        match result {
            Ok(_) => Ok(None),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                match self.claim_of_impl(claim.agent_id).await? {
                    Some(holder) => Ok(Some(holder)),
                    // Let go between the insert and this read: say so rather than retry.
                    None => Err(CoreError::Busy(
                        "the agent was just let go by another run; try again".into(),
                    )),
                }
            }
            Err(e) => Err(storage(e)),
        }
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
        .bind(enum_str(&source)?)
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(&self.pool)
        .await;
        match result {
            Ok(r) if r.rows_affected() == 0 => Err(not_found(&AgentKey::Id(id))),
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

    pub(super) async fn update_agent_profile_impl(
        &self,
        id: AgentId,
        profile: &AgentProfile,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET profile = ?, updated_at = ? WHERE id = ?")
            .bind(serde_json::to_string(profile).map_err(storage)?)
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(&AgentKey::Id(id)));
        }
        Ok(())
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
            return Err(not_found(&AgentKey::Id(id)));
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
            return Err(not_found(&AgentKey::Id(id)));
        }
        Ok(())
    }

    pub(super) async fn update_agent_config_impl(
        &self,
        id: AgentId,
        config: &serde_json::Value,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET config = ?, updated_at = ? WHERE id = ?")
            .bind(serde_json::to_string(config).map_err(storage)?)
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(&AgentKey::Id(id)));
        }
        Ok(())
    }

    pub(super) async fn update_agent_status_impl(
        &self,
        id: AgentId,
        status: AgentStatus,
    ) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE agents SET status = ?, updated_at = ? WHERE id = ?")
            .bind(enum_str(&status)?)
            .bind(Utc::now().to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(not_found(&AgentKey::Id(id)));
        }
        Ok(())
    }
}
