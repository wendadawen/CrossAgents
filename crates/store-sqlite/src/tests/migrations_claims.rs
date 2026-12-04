use chrono::Utc;
use crossagents_core::{
    AgentClaim, AgentId, ClaimRole, CoreError, Device, DeviceLevel, MessageId, RunId, Store,
    TaskId,
};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::agent;
use crate::{MIGRATOR, SqliteStore, known_migration, time_from};

/// A database file as 0.6.0 left it: only `0001_init` applied, and recorded as such.
async fn pool_at_migration_one(path: &std::path::Path) -> sqlx::SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(path)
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
    pool
}

async fn columns_of(store: &SqliteStore, table: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
        .bind(table)
        .fetch_all(store.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn revoke_device_hard_deletes_row_and_keeps_list_clean() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let device = Device {
        id: "dev-1".into(),
        name: "phone".into(),
        level: DeviceLevel::Write,
        created_at: now,
        last_seen_at: None,
        os: None,
    };
    store.insert_device(&device, "hash-1").await.unwrap();
    assert_eq!(store.list_devices().await.unwrap().len(), 1);
    assert!(store.device_by_hash("hash-1").await.unwrap().is_some());

    let revoked = store.revoke_device("dev-1").await.unwrap();
    assert_eq!(revoked.id, "dev-1");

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
        let pool = pool_at_migration_one(&path).await;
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
async fn migration_0004_drops_legacy_columns_and_renames_the_hub_changed_event() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let now = Utc::now().to_rfc3339();
    {
        let pool = pool_at_migration_one(&path).await;
        sqlx::query(
            "INSERT INTO agents (id, name, plugin, role, profile, node, home, cwd, status, created_at)
             VALUES (?, 'old', 'claude', 'worker', '{\"avatar\":\"A\"}', 'old-node', '/tmp', '/tmp', 'stopped', ?)",
        )
        .bind(AgentId::new().to_string())
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO devices (id, name, kind, level, token_hash, created_at)
             VALUES ('d1', 'phone', 'client', 'write', 'h1', ?)",
        )
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        for (kind, data) in [("node.changed", r#"{"id":"hub-1"}"#), ("hub.started", r#"{"version":"0"}"#)] {
            sqlx::query("INSERT INTO events (id, ts, schema, type, data) VALUES (?, ?, 1, ?, ?)")
                .bind(uuid::Uuid::now_v7().to_string())
                .bind(&now)
                .bind(kind)
                .bind(data)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool.close().await;
    }

    let store = SqliteStore::open(&path).await.unwrap();
    let kinds: Vec<String> = sqlx::query_scalar("SELECT type FROM events ORDER BY seq")
        .fetch_all(store.pool())
        .await
        .unwrap();
    assert_eq!(kinds, ["hub.changed", "hub.started"]);
    assert!(matches!(
        store.events_since(0, 10).await.unwrap()[0].kind,
        crossagents_core::EventKind::HubChanged { .. }
    ));

    let devices = columns_of(&store, "devices").await;
    assert!(!devices.iter().any(|c| c == "revoked_at" || c == "kind"), "{devices:?}");
    let agents = columns_of(&store, "agents").await;
    assert!(
        !agents.iter().any(|c| c == "role" || c == "profile" || c == "node"),
        "{agents:?}"
    );
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_index_list('devices')",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert!(indexes.iter().any(|i| i == "devices_name_unique"), "{indexes:?}");
    assert!(!indexes.iter().any(|i| i == "devices_active_name"), "{indexes:?}");

    // Rows survive, and the new unique index still refuses a second device of that name.
    let kept = store.list_devices().await.unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "phone");
    let twin = Device { id: "d2".into(), ..kept[0].clone() };
    assert!(matches!(
        store.insert_device(&twin, "h2").await,
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(store.list_agents().await.unwrap().len(), 1);
    store.close().await;
}

#[tokio::test]
async fn sqlite_device_conflicts_and_timestamp_comparison() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let device = Device {
        id: "dev-1".into(),
        name: "conflict".into(),
        level: DeviceLevel::Read,
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
        last_seen_at: None,
        os: None,
    };
    store.insert_device(&device, "hash-1").await.unwrap();

    let mut other = Device { id: "dev-2".into(), ..device.clone() };
    let name_error = store.insert_device(&other, "hash-2").await.unwrap_err();
    assert!(matches!(&name_error, CoreError::Conflict(m) if m.contains("name")), "{name_error:?}");
    other.name = "another-name".into();
    let hash_error = store.insert_device(&other, "hash-1").await.unwrap_err();
    assert!(matches!(&hash_error, CoreError::Conflict(m) if m.contains("hash")), "{hash_error:?}");
    let id_error = store
        .insert_device(&Device { name: "third".into(), ..device.clone() }, "hash-3")
        .await
        .unwrap_err();
    assert!(matches!(&id_error, CoreError::Conflict(m) if m.contains("id")), "{id_error:?}");

    // Timestamps compare as instants, whatever their spelling: a stamp two minutes old (in
    // whole seconds with a `Z`) is stale and is replaced, one inside the minute is kept.
    let stale = (Utc::now() - chrono::Duration::minutes(2))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = 'dev-1'")
        .bind(&stale)
        .execute(store.pool())
        .await
        .unwrap();
    store.touch_device("dev-1").await.unwrap();
    let seen = store.list_devices().await.unwrap()[0].last_seen_at.unwrap();
    assert!(seen > Utc::now() - chrono::Duration::seconds(30), "{seen}");
    store.touch_device("dev-1").await.unwrap();
    assert_eq!(store.list_devices().await.unwrap()[0].last_seen_at, Some(seen));
}

#[tokio::test]
async fn one_claim_per_agent_and_runs_only_release_their_own() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let rex = agent("Rex");
    store.insert_team_agent(&rex).await.unwrap();
    let rex = rex.id;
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
    let rex = agent("Rex");
    store.insert_team_agent(&rex).await.unwrap();
    let rex = rex.id;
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

#[tokio::test]
async fn rename_device_conflict_returns_conflict() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let dev1 = Device {
        id: "dev-1".into(),
        name: "phone".into(),
        level: DeviceLevel::Write,
        created_at: now,
        last_seen_at: None,
        os: None,
    };
    let dev2 = Device {
        id: "dev-2".into(),
        name: "laptop".into(),
        level: DeviceLevel::Read,
        created_at: now,
        last_seen_at: None,
        os: None,
    };
    store.insert_device(&dev1, "hash-1").await.unwrap();
    store.insert_device(&dev2, "hash-2").await.unwrap();

    let err = store.rename_device("dev-2", "phone").await.unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "{err:?}");

    let devices = store.list_devices().await.unwrap();
    let back = devices.iter().find(|d| d.id == "dev-2").unwrap();
    assert_eq!(back.name, "laptop");

    let renamed = store.rename_device("dev-2", "tablet").await.unwrap();
    assert_eq!(renamed.name, "tablet");
}

#[tokio::test]
async fn migration_0003_backfills_event_message_id_and_human_run_id_with_indexes() {
    use crossagents_core::{EventKind, HumanItem, HumanItemKind, HumanItemStatus, MessageSource};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy_v2.db");
    let alice = agent("alice");
    let run = super::finished_run();
    let msg_id = MessageId::new();
    let thread_id = MessageId::new();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let now_str = now.to_rfc3339();

    {
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../../migrations/0001_init.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../../migrations/0002_perf_and_lifecycle.sql"))
            .execute(&pool)
            .await
            .unwrap();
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
        for version in [1_i64, 2_i64] {
            let m = MIGRATOR
                .migrations
                .iter()
                .find(|m| m.version == version)
                .unwrap();
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?1, ?2, TRUE, ?3, 0)",
            )
            .bind(m.version)
            .bind(&*m.description)
            .bind(&*m.checksum)
            .execute(&pool)
            .await
            .unwrap();
        }

        let input_data = serde_json::json!({
            "id": alice.id,
            "message_id": msg_id,
            "thread": thread_id,
            "text": "hello from 0002",
            "queued": false
        })
        .to_string();
        sqlx::query(
            "INSERT INTO events (id, ts, schema, type, data, agent_id)
             VALUES (?, ?, 1, 'agent.input', ?, ?)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&now_str)
        .bind(input_data)
        .bind(alice.id.to_string())
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO runs (id, status, created_at, updated_at, data)
             VALUES (?, 'completed', ?, ?, ?)",
        )
        .bind(run.id.to_string())
        .bind(&now_str)
        .bind(&now_str)
        .bind(serde_json::to_string(&run).unwrap())
        .execute(&pool)
        .await
        .unwrap();

        let mk_item = |id: &str, run_id: Option<RunId>| HumanItem {
            id: id.into(),
            kind: HumanItemKind::Notice,
            from: alice.id,
            run_id,
            task_id: None,
            text: id.into(),
            detail: None,
            options: Vec::new(),
            default: None,
            timeout_at: None,
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: None,
            created_at: now,
        };
        for item in [mk_item("hi-run", Some(run.id)), mk_item("hi-none", None)] {
            sqlx::query(
                "INSERT INTO human_items (id, status, created_at, data) VALUES (?, 'open', ?, ?)",
            )
            .bind(&item.id)
            .bind(&now_str)
            .bind(serde_json::to_string(&item).unwrap())
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;
    }

    let store = SqliteStore::open(&path).await.unwrap();

    // Backfilled event message_id + indexed find_message.
    let stored_mid: Option<String> =
        sqlx::query_scalar("SELECT message_id FROM events WHERE type = 'agent.input'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(stored_mid.as_deref(), Some(msg_id.to_string().as_str()));
    assert_eq!(
        store.find_message(msg_id).await.unwrap(),
        Some((Some(thread_id), "hello from 0002".into()))
    );

    // Backfilled human_items.run_id + indexed delete_run.
    let hi_run_col: Option<String> =
        sqlx::query_scalar("SELECT run_id FROM human_items WHERE id = 'hi-run'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    let hi_none_col: Option<String> =
        sqlx::query_scalar("SELECT run_id FROM human_items WHERE id = 'hi-none'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(hi_run_col.as_deref(), Some(run.id.to_string().as_str()));
    assert_eq!(hi_none_col, None);

    store.delete_run(run.id).await.unwrap();
    let remaining: Vec<_> = store
        .list_human_items(false)
        .await
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(remaining, vec!["hi-none"]);

    // Live writes populate the indexed columns too.
    let live_msg = MessageId::new();
    store
        .append_event(EventKind::AgentInput {
            id: alice.id,
            message_id: live_msg,
            text: "live message".into(),
            queued: false,
            queued_reason: None,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(
        store.find_message(live_msg).await.unwrap(),
        Some((None, "live message".into()))
    );

    // Verify all 4 new indexes exist.
    let indexes: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'index'")
            .fetch_all(store.pool())
            .await
            .unwrap();
    for expected in [
        "idx_events_input_message_id",
        "idx_human_items_run_id",
        "idx_events_type_seq",
        "idx_events_agent_type_seq",
    ] {
        assert!(
            indexes.iter().any(|name| name == expected),
            "missing index {expected}"
        );
    }
    store.close().await;
}


#[tokio::test]
async fn session_domain_migration_preserves_identity_and_rejects_conversion() {
    use crossagents_core::{SessionDomain, Work, WorkId, store::SessionIdentity};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let old = pool_at_migration_one(&path).await;
    let solo = agent("Solo");
    let lead = agent("Lead");
    let mate = agent("Mate");
    for entry in [&solo, &lead, &mate] {
        sqlx::query("INSERT INTO agents (id,name,plugin,role,home,cwd,status,created_at) VALUES (?,?,?,?,?,?,?,?)")
            .bind(entry.id.to_string()).bind(&entry.name).bind(&entry.plugin).bind("worker")
            .bind(entry.home.to_string_lossy().to_string()).bind(entry.cwd.to_string_lossy().to_string())
            .bind("stopped").bind(entry.created_at.to_rfc3339())
            .execute(&old).await.unwrap();
    }
    let now = Utc::now();
    let work = Work {
        id: WorkId::new(), title: "Existing team".into(), repo: lead.home.clone(),
        lead: lead.id, team: vec![mate.id], team_permission: None, created_at: now, updated_at: now, archived_at: None,
    };
    sqlx::query("INSERT INTO works (id,created_at,updated_at,data) VALUES (?,?,?,?)")
        .bind(work.id.to_string()).bind(now.to_rfc3339()).bind(now.to_rfc3339())
        .bind(serde_json::to_string(&work).unwrap()).execute(&old).await.unwrap();
    old.close().await;
    for _ in 0..2 {
        let store = SqliteStore::open(&path).await.unwrap();
        assert_eq!(store.session_domain(solo.id).await.unwrap(), SessionDomain::Solo);
        assert_eq!(store.team_work(solo.id).await.unwrap(), None);
        for id in [lead.id, mate.id] {
            assert_eq!(store.session_domain(id).await.unwrap(), SessionDomain::Team);
            assert_eq!(store.team_work(id).await.unwrap(), Some(work.id));
        }
        let roster = store.roster_snapshot().await.unwrap();
        assert_eq!(roster.len(), 3);
        for (id, identity) in [
            (solo.id, SessionIdentity::Solo),
            (lead.id, SessionIdentity::Team(Some(work.id))),
            (mate.id, SessionIdentity::Team(Some(work.id))),
        ] {
            let entry = roster.iter().find(|entry| entry.agent.id == id).unwrap();
            assert_eq!(entry.identity, identity);
            assert_eq!(entry.agent, store.get_agent(id).await.unwrap());
            assert_eq!(entry.last_activity_at, None);
        }
        assert_eq!(store.get_work(work.id).await.unwrap(), work);
        let blocked = sqlx::query("UPDATE agents SET session_domain='team' WHERE id=?")
            .bind(solo.id.to_string()).execute(store.pool()).await;
        assert!(blocked.is_err());
        let mut other = work.clone();
        other.id = WorkId::new();
        assert!(store.insert_work(&other).await.is_err());
        assert!(store.claim_agent(&AgentClaim::new(solo.id, RunId::new(), None, ClaimRole::Lead, false)).await.is_err());
    }
}

#[tokio::test]
async fn team_permission_migration_requires_unanimous_explicit_owned_workers() {
    use crossagents_core::{Work, WorkId, driver::TeamPermission};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-team-permissions.db");
    let pool = pool_at_migration_one(&path).await;
    let mut groups = Vec::new();
    for (group_name, choices, expected) in [
        ("unanimous", [Some("guard"), Some("guard")], Some(TeamPermission::Guard)),
        ("explicit", [Some("bypass"), Some("bypass")], Some(TeamPermission::Bypass)),
        ("denied", [Some("deny"), Some("deny")], Some(TeamPermission::Deny)),
        ("mixed", [Some("bypass"), Some("deny")], None),
        ("partial", [Some("bypass"), None], None),
        ("unset", [None, None], None),
        ("unrecognized", [Some("unknown"), Some("unknown")], None),
    ] {
        let lead = agent(&format!("{group_name}-lead"));
        let members = [agent(&format!("{group_name}-first")), agent(&format!("{group_name}-second"))];
        for (entry, choice) in std::iter::once((&lead, Some("deny"))).chain(members.iter().zip(choices)) {
            let mut config = json!({"account":"preserve"});
            if let Some(choice) = choice { config["permission"] = json!(choice); }
            sqlx::query("INSERT INTO agents (id,name,plugin,role,home,cwd,status,created_at,config) VALUES (?,?,?,?,?,?,?,?,?)")
                .bind(entry.id.to_string()).bind(&entry.name).bind(&entry.plugin).bind("worker")
                .bind(entry.home.to_string_lossy().to_string()).bind(entry.cwd.to_string_lossy().to_string())
                .bind("stopped").bind(entry.created_at.to_rfc3339()).bind(config.to_string())
                .execute(&pool).await.unwrap();
        }
        let now = Utc::now();
        let work = Work {
            id: WorkId::new(), title: group_name.into(), repo: lead.home.clone(), lead: lead.id,
            team: members.iter().map(|a| a.id).collect(), team_permission: None,
            created_at: now, updated_at: now, archived_at: None,
        };
        // Simulate the pre-contract Work wire shape.
        let mut data = serde_json::to_value(&work).unwrap();
        data.as_object_mut().unwrap().remove("team_permission");
        sqlx::query("INSERT INTO works (id,created_at,updated_at,data) VALUES (?,?,?,?)")
            .bind(work.id.to_string()).bind(now.to_rfc3339()).bind(now.to_rfc3339())
            .bind(data.to_string()).execute(&pool).await.unwrap();
        groups.push((work, choices, expected));
    }
    pool.close().await;
    let store = SqliteStore::open(&path).await.unwrap();
    let column: (String, i64) = sqlx::query_as(
        "SELECT type, hidden FROM pragma_table_xinfo('works') WHERE name = 'team_permission'",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(column, ("TEXT".into(), 2), "permission must be a virtual generated column");
    for (work, choices, expected) in groups {
        assert_eq!(store.get_work(work.id).await.unwrap().team_permission, expected);
        let projected: Option<String> = sqlx::query_scalar("SELECT team_permission FROM works WHERE id = ?")
            .bind(work.id.to_string()).fetch_one(store.pool()).await.unwrap();
        assert_eq!(projected.as_deref(), expected.and(choices[0]));
        let independent_write = sqlx::query("UPDATE works SET team_permission = ? WHERE id = ?")
            .bind("deny").bind(work.id.to_string()).execute(store.pool()).await;
        assert!(independent_write.is_err(), "a projected permission cannot be set independently");
        assert_eq!(store.get_agent(work.lead).await.unwrap().config["permission"], "deny");
        for (id, choice) in work.team.into_iter().zip(choices) {
            let projected = store.get_agent(id).await.unwrap();
            assert_eq!(projected.config.get("permission").and_then(|v| v.as_str()), choice);
            assert_eq!(projected.config["account"], "preserve");
            let stored: String = sqlx::query_scalar("SELECT config FROM agents WHERE id = ?")
                .bind(id.to_string()).fetch_one(store.pool()).await.unwrap();
            let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
            assert_eq!(stored.get("permission").and_then(|v| v.as_str()), if expected.is_some() { None } else { choice });
        }
    }
}
