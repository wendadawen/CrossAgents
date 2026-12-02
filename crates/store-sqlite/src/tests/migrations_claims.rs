use chrono::Utc;
use crossagents_core::{
    AgentClaim, AgentId, ClaimRole, CoreError, Device, DeviceKind, DeviceLevel, MessageId, RunId,
    Store, TaskId,
};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::agent;
use crate::{MIGRATOR, SqliteStore, known_migration, time_from};

#[tokio::test]
async fn revoke_device_hard_deletes_row_and_keeps_list_clean() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let device = Device {
        id: "dev-1".into(),
        name: "phone".into(),
        kind: DeviceKind::Client,
        level: DeviceLevel::Write,
        created_at: now,
        last_seen_at: None,
        revoked_at: None,
        os: None,
    };
    store.insert_device(&device, "hash-1").await.unwrap();
    assert_eq!(store.list_devices().await.unwrap().len(), 1);
    assert!(store.device_by_hash("hash-1").await.unwrap().is_some());

    let (revoked, newly_revoked) = store.revoke_device("dev-1").await.unwrap();
    assert!(newly_revoked);
    assert_eq!(revoked.id, "dev-1");
    assert!(revoked.revoked_at.is_some());

    assert!(store.list_devices().await.unwrap().is_empty());
    assert!(store.device_by_hash("hash-1").await.unwrap().is_none());
    assert!(matches!(
        store.revoke_device("dev-1").await,
        Err(CoreError::NotFound { kind: "device", .. })
    ));

    // The same name can now be reused because the row was physically deleted.
    let replacement = Device {
        id: "dev-2".into(),
        ..device
    };
    store.insert_device(&replacement, "hash-2").await.unwrap();
    assert_eq!(store.list_devices().await.unwrap().len(), 1);
}

#[tokio::test]
async fn migration_0002_backfills_agent_id_updated_at_and_cleans_revoked_devices() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let alice = agent("alice");
    let now = Utc::now().to_rfc3339();

    {
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        let init_sql = include_str!("../../migrations/0001_init.sql");
        sqlx::raw_sql(init_sql).execute(&pool).await.unwrap();
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
                version BIGINT PRIMARY KEY,
                description TEXT NOT NULL,
                installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                success BOOLEAN NOT NULL,
                checksum BLOB NOT NULL,
                execution_time BIGINT NOT NULL
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        let v1 = MIGRATOR
            .migrations
            .iter()
            .find(|m| m.version == 1)
            .expect("0001_init");
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (?1, ?2, TRUE, ?3, 0)",
        )
        .bind(v1.version)
        .bind(&*v1.description)
        .bind(&*v1.checksum)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO agents (id, name, plugin, role, home, cwd, status, created_at)
             VALUES (?, ?, 'claude', 'worker', '/tmp', '/tmp', 'stopped', ?)",
        )
        .bind(alice.id.to_string())
        .bind(&alice.name)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let created_data = serde_json::json!({ "agent": alice }).to_string();
        let input_data = serde_json::json!({
            "id": alice.id,
            "message_id": MessageId::new(),
            "text": "hi",
            "queued": false
        })
        .to_string();
        sqlx::query(
            "INSERT INTO events (id, ts, schema, type, data) VALUES (?, ?, 1, 'agent.created', ?)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&now)
        .bind(created_data)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO events (id, ts, schema, type, data) VALUES (?, ?, 1, 'agent.input', ?)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&now)
        .bind(input_data)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO devices (id, name, kind, level, token_hash, created_at, revoked_at)
             VALUES ('rev-1', 'old-phone', 'client', 'read', 'old-hash', ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO devices (id, name, kind, level, token_hash, created_at)
             VALUES ('act-1', 'active-phone', 'client', 'admin', 'act-hash', ?)",
        )
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        pool.close().await;
    }

    let store = SqliteStore::open(&path).await.unwrap();
    let events = store.agent_events(alice.id, 0, 10).await.unwrap();
    assert_eq!(events.len(), 2);

    let devices = store.list_devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "act-1");

    let updated_at: Option<String> =
        sqlx::query_scalar("SELECT updated_at FROM agents WHERE id = ?")
            .bind(alice.id.to_string())
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(updated_at.as_deref(), Some(now.as_str()));

    // Ensure works.archived_at column exists.
    let works_cols: Vec<String> = sqlx::query("PRAGMA table_info(works)")
        .fetch_all(store.pool())
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<String, _>("name"))
        .collect();
    assert!(works_cols.iter().any(|c| c == "archived_at"));
    store.close().await;
}

#[tokio::test]
async fn one_claim_per_agent_and_runs_only_release_their_own() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let rex = AgentId::new();
    let (run_a, run_b) = (RunId::new(), RunId::new());
    let task = TaskId::new();
    let held = AgentClaim::new(rex, run_a, Some(task), ClaimRole::Worker, false);
    assert_eq!(store.claim_agent(&held).await.unwrap(), None);
    // Another run cannot take it, and learns who has it.
    let other = AgentClaim::new(rex, run_b, None, ClaimRole::Lead, false);
    let holder = store.claim_agent(&other).await.unwrap().unwrap();
    assert_eq!(holder.run_id, run_a);
    assert_eq!(holder.task_id, Some(task));
    assert_eq!(holder.role, ClaimRole::Worker);
    // Run B letting go of it touches nothing: the row is run A's.
    assert!(!store.release_agent(rex, run_b).await.unwrap());
    assert_eq!(store.claim_of(rex).await.unwrap().unwrap().run_id, run_a);
    assert_eq!(store.list_claims(Some(run_b)).await.unwrap(), vec![]);
    assert!(store.release_agent(rex, run_a).await.unwrap());
    assert_eq!(store.claim_of(rex).await.unwrap(), None);
    assert_eq!(store.claim_agent(&other).await.unwrap(), None);
    assert_eq!(store.list_claims(Some(run_b)).await.unwrap(), vec![other]);
}

#[tokio::test]
async fn two_runs_claiming_at_once_only_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    // A file, so the two claims go over separate connections.
    let store = SqliteStore::open(&dir.path().join("state.db"))
        .await
        .unwrap();
    let rex = AgentId::new();
    let (a, b) = (
        AgentClaim::new(rex, RunId::new(), None, ClaimRole::Worker, false),
        AgentClaim::new(rex, RunId::new(), None, ClaimRole::Worker, false),
    );
    let (ra, rb) = tokio::join!(store.claim_agent(&a), store.claim_agent(&b));
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    assert!(ra.is_none() ^ rb.is_none(), "{ra:?} {rb:?}");
    let winner = if ra.is_none() { &a } else { &b };
    assert_eq!(ra.or(rb).unwrap().run_id, winner.run_id);
    store.close().await;
}

/// a database written by a newer build says so, instead of refusing to
/// open with "migration 11 was previously applied but is missing".
#[tokio::test]
async fn a_database_from_a_newer_build_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    // A migration this build does not ship, as a newer hub leaves behind.
    {
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (?, 'from a newer build', TRUE, X'00', 0)",
        )
        .bind(known_migration() + 1)
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
    }
    let err = match SqliteStore::open(&path).await {
        Ok(_) => panic!("a database from a newer build must not open"),
        Err(err) => err.to_string(),
    };
    assert!(err.contains("comes from a newer CrossAgents"), "{err}");
    assert!(err.contains("upgrade"), "{err}");
}
