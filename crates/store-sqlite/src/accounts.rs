use std::collections::HashMap;

use chrono::{DateTime, Utc};
use crossagents_core::{Account, CoreError, EgressRecord};
use sqlx::Row;

use crate::{SqliteStore, storage};

impl SqliteStore {
    pub(super) async fn unavailable_model_impl(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
    ) -> Result<Option<String>, CoreError> {
        sqlx::query_scalar(
            "SELECT error FROM unavailable_models WHERE plugin = ? AND account = ? AND model = ?",
        )
        .bind(plugin)
        .bind(account)
        .bind(model)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)
    }

    pub(super) async fn record_unavailable_model_impl(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
        error: &str,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO unavailable_models (plugin, account, model, observed_at, error)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(plugin, account, model) DO UPDATE SET
                observed_at = excluded.observed_at,
                error = excluded.error",
        )
        .bind(plugin)
        .bind(account)
        .bind(model)
        .bind(Utc::now().to_rfc3339())
        .bind(error)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn clear_unavailable_model_impl(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
    ) -> Result<(), CoreError> {
        // Avoid acquiring SQLite's exclusive write lock on every model refresh when no row exists
        // (the common case when accounts report dozens of healthy models).
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM unavailable_models WHERE plugin = ? AND account = ? AND model = ? LIMIT 1",
        )
        .bind(plugin)
        .bind(account)
        .bind(model)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        if exists.is_none() {
            return Ok(());
        }
        sqlx::query(
            "DELETE FROM unavailable_models WHERE plugin = ? AND account = ? AND model = ?",
        )
        .bind(plugin)
        .bind(account)
        .bind(model)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn context_windows_impl(
        &self,
        plugin: &str,
        account: &str,
    ) -> Result<HashMap<String, u64>, CoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT model, size FROM context_windows WHERE plugin = ? AND account = ?",
        )
        .bind(plugin)
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        Ok(rows
            .into_iter()
            .map(|(model, size)| (model, size.max(0) as u64))
            .collect())
    }

    pub(super) async fn record_context_window_impl(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
        size: u64,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO context_windows (plugin, account, model, size, observed_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(plugin, account, model) DO UPDATE SET
                observed_at = excluded.observed_at,
                size = excluded.size",
        )
        .bind(plugin)
        .bind(account)
        .bind(model)
        .bind(size as i64)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn insert_account_impl(&self, account: &Account) -> Result<(), CoreError> {
        let result = sqlx::query(
            "INSERT INTO accounts (id, provider, created_at, data) VALUES (?, ?, ?, ?)",
        )
        .bind(account.id.clone())
        .bind(account.provider.clone())
        .bind(account.created_at.to_rfc3339())
        .bind(serde_json::to_string(account).map_err(storage)?)
        .execute(&self.pool)
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(CoreError::Conflict(
                format!("account {:?} already exists", account.id),
            )),
            Err(e) => Err(storage(e)),
        }
    }

    pub(super) async fn update_account_impl(&self, account: &Account) -> Result<(), CoreError> {
        let result = sqlx::query("UPDATE accounts SET data = ? WHERE id = ?")
            .bind(serde_json::to_string(account).map_err(storage)?)
            .bind(account.id.clone())
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound {
                kind: "account",
                id: account.id.clone(),
            });
        }
        Ok(())
    }

    pub(super) async fn rename_account_impl(
        &self,
        old_id: &str,
        account: &Account,
    ) -> Result<(), CoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(storage)?;
        let result = sqlx::query("UPDATE accounts SET id = ?, data = ? WHERE id = ?")
            .bind(account.id.clone())
            .bind(serde_json::to_string(account).map_err(storage)?)
            .bind(old_id.to_owned())
            .execute(&mut *tx)
            .await;
        match result {
            Ok(done) if done.rows_affected() == 0 => {
                tx.rollback().await.map_err(storage)?;
                return Err(CoreError::NotFound {
                    kind: "account",
                    id: old_id.to_owned(),
                });
            }
            Ok(_) => {}
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                tx.rollback().await.map_err(storage)?;
                return Err(CoreError::Conflict(format!(
                    "account {:?} already exists",
                    account.id
                )));
            }
            Err(e) => {
                tx.rollback().await.map_err(storage)?;
                return Err(storage(e));
            }
        }
        sqlx::query("UPDATE egress_records SET account = ? WHERE account = ?")
            .bind(account.id.clone())
            .bind(old_id.to_owned())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("UPDATE OR REPLACE unavailable_models SET account = ? WHERE account = ?")
            .bind(account.id.clone())
            .bind(old_id.to_owned())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("UPDATE OR REPLACE context_windows SET account = ? WHERE account = ?")
            .bind(account.id.clone())
            .bind(old_id.to_owned())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        let agent_rows = sqlx::query("SELECT id, config FROM agents")
            .fetch_all(&mut *tx)
            .await
            .map_err(storage)?;
        let now = Utc::now().to_rfc3339();
        for row in agent_rows {
            let agent_id: String = row.try_get("id").map_err(storage)?;
            let raw_config: String = row.try_get("config").map_err(storage)?;
            if let Ok(mut cfg) = serde_json::from_str::<serde_json::Value>(&raw_config)
                && let Some(obj) = cfg.as_object_mut()
                && obj.get("account").and_then(|v| v.as_str()) == Some(old_id)
            {
                obj.insert(
                    "account".to_owned(),
                    serde_json::Value::String(account.id.clone()),
                );
                let updated = serde_json::to_string(&cfg).map_err(storage)?;
                sqlx::query("UPDATE agents SET config = ?, updated_at = ? WHERE id = ?")
                    .bind(updated)
                    .bind(&now)
                    .bind(agent_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage)?;
            }
        }
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn get_account_impl(&self, id: &str) -> Result<Account, CoreError> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM accounts WHERE id = ?")
            .bind(id.to_owned())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        let data = data.ok_or_else(|| CoreError::NotFound {
            kind: "account",
            id: id.to_owned(),
        })?;
        serde_json::from_str(&data).map_err(storage)
    }

    pub(super) async fn list_accounts_impl(&self) -> Result<Vec<Account>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar("SELECT data FROM accounts ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(super) async fn delete_account_impl(&self, id: &str) -> Result<(), CoreError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage)?;
        let result = sqlx::query("DELETE FROM accounts WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        if result.rows_affected() == 0 {
            tx.rollback().await.map_err(storage)?;
            return Err(CoreError::NotFound {
                kind: "account",
                id: id.to_owned(),
            });
        }
        sqlx::query("DELETE FROM context_windows WHERE account = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM unavailable_models WHERE account = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        sqlx::query("DELETE FROM egress_records WHERE account = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(())
    }

    pub(super) async fn insert_egress_record_impl(
        &self,
        record: &EgressRecord,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO egress_records (account, egress_ip, asn, country, at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&record.account)
        .bind(&record.egress_ip)
        .bind(&record.asn)
        .bind(&record.country)
        .bind(record.at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn list_egress_records_impl(
        &self,
        account: &str,
    ) -> Result<Vec<EgressRecord>, CoreError> {
        let rows = sqlx::query(
            "SELECT account, egress_ip, asn, country, at FROM egress_records WHERE account = ? ORDER BY julianday(at), rowid",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                let at: String = row.try_get("at").map_err(storage)?;
                Ok(EgressRecord {
                    account: row.try_get("account").map_err(storage)?,
                    egress_ip: row.try_get("egress_ip").map_err(storage)?,
                    asn: row.try_get("asn").map_err(storage)?,
                    country: row.try_get("country").map_err(storage)?,
                    at: DateTime::parse_from_rfc3339(&at)
                        .map_err(storage)?
                        .with_timezone(&Utc),
                })
            })
            .collect()
    }
}
