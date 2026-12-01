use chrono::{DateTime, Utc};
use crossagents_core::{CoreError, Device, DeviceLevel, DeviceOs};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteStore, storage};

fn device_row(row: SqliteRow) -> Result<Device, CoreError> {
    let parse = |key: &str| -> Result<DateTime<Utc>, CoreError> {
        let value: String = row.try_get(key).map_err(storage)?;
        Ok(DateTime::parse_from_rfc3339(&value)
            .map_err(storage)?
            .with_timezone(&Utc))
    };
    let optional = |key: &str| -> Result<Option<DateTime<Utc>>, CoreError> {
        let value: Option<String> = row.try_get(key).map_err(storage)?;
        value
            .map(|v| {
                DateTime::parse_from_rfc3339(&v)
                    .map(|t| t.with_timezone(&Utc))
                    .map_err(storage)
            })
            .transpose()
    };
    Ok(Device {
        id: row.try_get("id").map_err(storage)?,
        name: row.try_get("name").map_err(storage)?,
        kind: serde_json::from_value(serde_json::Value::String(
            row.try_get("kind").map_err(storage)?,
        ))
        .map_err(storage)?,
        level: serde_json::from_value(serde_json::Value::String(
            row.try_get("level").map_err(storage)?,
        ))
        .map_err(storage)?,
        created_at: parse("created_at")?,
        last_seen_at: optional("last_seen_at")?,
        revoked_at: optional("revoked_at")?,
        os: row
            .try_get::<Option<String>, _>("os")
            .map_err(storage)?
            .and_then(|v| DeviceOs::parse_reported(&v)),
    })
}

impl SqliteStore {
    pub(super) async fn insert_device_impl(
        &self,
        d: &Device,
        hash: &str,
    ) -> Result<(), CoreError> {
        let result = sqlx::query(
            "INSERT INTO devices (id,name,kind,level,token_hash,created_at,os) VALUES (?,?,?,?,?,?,?)",
        )
        .bind(&d.id)
        .bind(&d.name)
        .bind(
            serde_json::to_value(d.kind)
                .map_err(storage)?
                .as_str()
                .unwrap(),
        )
        .bind(
            serde_json::to_value(d.level)
                .map_err(storage)?
                .as_str()
                .unwrap(),
        )
        .bind(hash)
        .bind(d.created_at.to_rfc3339())
        .bind(d.os.map(|os| os.word()))
        .execute(&self.pool)
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(CoreError::Conflict(
                if e.message().contains("devices.token_hash") {
                    "device token hash already exists".into()
                } else if e.message().contains("devices.name") {
                    format!("device name {:?} already exists", d.name)
                } else {
                    format!("device id {:?} already exists", d.id)
                },
            )),
            Err(e) => Err(storage(e)),
        }
    }

    pub(super) async fn list_devices_impl(&self) -> Result<Vec<Device>, CoreError> {
        sqlx::query("SELECT * FROM devices ORDER BY created_at, id")
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .into_iter()
            .map(device_row)
            .collect()
    }

    pub(super) async fn device_by_hash_impl(
        &self,
        hash: &str,
    ) -> Result<Option<Device>, CoreError> {
        sqlx::query("SELECT * FROM devices WHERE token_hash = ? AND revoked_at IS NULL")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(device_row)
            .transpose()
    }

    pub(super) async fn revoke_device_impl(&self, id: &str) -> Result<(Device, bool), CoreError> {
        let row = sqlx::query("DELETE FROM devices WHERE id = ? RETURNING *")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        match row {
            Some(row) => {
                let mut device = device_row(row)?;
                let newly_revoked = device.revoked_at.is_none();
                if newly_revoked {
                    device.revoked_at = Some(Utc::now());
                }
                Ok((device, newly_revoked))
            }
            None => Err(CoreError::NotFound {
                kind: "device",
                id: id.into(),
            }),
        }
    }

    pub(super) async fn touch_device_impl(&self, id: &str) -> Result<(), CoreError> {
        let now = Utc::now();
        sqlx::query(
            "UPDATE devices SET last_seen_at = ?
             WHERE id = ? AND revoked_at IS NULL
               AND (last_seen_at IS NULL OR julianday(last_seen_at) <= julianday(?))",
        )
        .bind(now.to_rfc3339())
        .bind(id)
        .bind((now - chrono::Duration::minutes(1)).to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn set_device_os_impl(
        &self,
        id: &str,
        os: DeviceOs,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "UPDATE devices SET os = ? WHERE id = ? AND revoked_at IS NULL AND (os IS NULL OR os <> ?)",
        )
        .bind(os.word())
        .bind(id)
        .bind(os.word())
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(super) async fn set_device_level_impl(
        &self,
        id: &str,
        level: DeviceLevel,
    ) -> Result<Device, CoreError> {
        let row = sqlx::query(
            "UPDATE devices SET level = ? WHERE id = ? AND revoked_at IS NULL RETURNING *",
        )
        .bind(level.word())
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        if let Some(row) = row {
            return device_row(row);
        }
        let existing = sqlx::query("SELECT * FROM devices WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        if existing.is_some() {
            return Err(CoreError::Conflict(format!("device {id} is revoked")));
        }
        Err(CoreError::NotFound {
            kind: "device",
            id: id.into(),
        })
    }

    pub(super) async fn rename_device_impl(
        &self,
        id: &str,
        name: &str,
    ) -> Result<Device, CoreError> {
        let row = sqlx::query(
            "UPDATE devices SET name = ? WHERE id = ? AND revoked_at IS NULL RETURNING *",
        )
        .bind(name)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        if let Some(row) = row {
            return device_row(row);
        }
        let existing = sqlx::query("SELECT * FROM devices WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?;
        if existing.is_some() {
            return Err(CoreError::Conflict(format!("device {id} is revoked")));
        }
        Err(CoreError::NotFound {
            kind: "device",
            id: id.into(),
        })
    }
}
