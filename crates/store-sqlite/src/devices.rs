use chrono::Utc;
use crossagents_core::{CoreError, Device, DeviceLevel, DeviceOs};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteStore, enum_from, storage, time_from};

fn device_row(row: SqliteRow) -> Result<Device, CoreError> {
    let text = |key: &str| row.try_get::<String, _>(key).map_err(storage);
    let optional = |key: &str| row.try_get::<Option<String>, _>(key).map_err(storage);
    Ok(Device {
        id: text("id")?,
        name: text("name")?,
        level: enum_from(&text("level")?)?,
        created_at: time_from(&text("created_at")?)?,
        last_seen_at: optional("last_seen_at")?
            .as_deref()
            .map(time_from)
            .transpose()?,
        os: optional("os")?.and_then(|v| DeviceOs::parse_reported(&v)),
    })
}

fn map_device_db_err(err: sqlx::Error, id: &str, name: &str) -> CoreError {
    match err {
        sqlx::Error::Database(e) if e.is_unique_violation() => CoreError::Conflict(
            if e.message().contains("devices.token_hash") {
                "device token hash already exists".into()
            } else if e.message().contains("devices.name") {
                format!("device name {name:?} already exists")
            } else {
                format!("device id {id:?} already exists")
            },
        ),
        other => storage(other),
    }
}

fn device_not_found(id: &str) -> CoreError {
    CoreError::NotFound {
        kind: "device",
        id: id.into(),
    }
}

impl SqliteStore {
    pub(super) async fn insert_device_impl(
        &self,
        d: &Device,
        hash: &str,
    ) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO devices (id,name,level,token_hash,created_at,os) VALUES (?,?,?,?,?,?)",
        )
        .bind(&d.id)
        .bind(&d.name)
        .bind(d.level.word())
        .bind(hash)
        .bind(d.created_at.to_rfc3339())
        .bind(d.os.map(|os| os.word()))
        .execute(&self.pool)
        .await
        .map_err(|e| map_device_db_err(e, &d.id, &d.name))?;
        Ok(())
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
        sqlx::query("SELECT * FROM devices WHERE token_hash = ?")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(device_row)
            .transpose()
    }

    pub(super) async fn revoke_device_impl(&self, id: &str) -> Result<Device, CoreError> {
        sqlx::query("DELETE FROM devices WHERE id = ? RETURNING *")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(device_row)
            .transpose()?
            .ok_or_else(|| device_not_found(id))
    }

    pub(super) async fn touch_device_impl(&self, id: &str) -> Result<(), CoreError> {
        let now = Utc::now();
        sqlx::query(
            "UPDATE devices SET last_seen_at = ?
             WHERE id = ?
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
            "UPDATE devices SET os = ? WHERE id = ? AND (os IS NULL OR os <> ?)",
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
            "UPDATE devices SET level = ? WHERE id = ? RETURNING *",
        )
        .bind(level.word())
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        row.map(device_row)
            .transpose()?
            .ok_or_else(|| device_not_found(id))
    }

    pub(super) async fn rename_device_impl(
        &self,
        id: &str,
        name: &str,
    ) -> Result<Device, CoreError> {
        let row = sqlx::query(
            "UPDATE devices SET name = ? WHERE id = ? RETURNING *",
        )
        .bind(name)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_device_db_err(e, id, name))?;
        row.map(device_row)
            .transpose()?
            .ok_or_else(|| device_not_found(id))
    }
}
