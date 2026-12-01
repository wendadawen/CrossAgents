use std::path::{Path, PathBuf};

use chrono::Utc;
use crossagents_core::{
    Account, Agent, AgentClaim, AgentId, AgentKey, AgentProfile, AgentStatus, ClaimRole,
    CoreError, Device, DeviceKind, DeviceLevel, EventKind, HumanItem, MessageId, NameSource, Note,
    NoteScope, NoticeClass, OutputStream, Role, Run, RunConfig, RunHistory, RunId, RunStatus,
    SessionSearchQuery, Store, Task, TaskId, TaskReport, TaskRun, TaskRunOutcome, TaskSpec,
    TaskStatus,
};
use sqlx::Row;

use super::*;

#[tokio::test]
async fn context_windows_are_written_overwritten_and_dropped_with_the_account() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    assert!(
        store
            .context_windows("claude", "a")
            .await
            .unwrap()
            .is_empty()
    );
    store
        .record_context_window("claude", "a", "opus", 200_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "a", "claude-opus-5-5", 1_000_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "a", "opus", 1_000_000)
        .await
        .unwrap();
    store
        .record_context_window("claude", "b", "opus", 5)
        .await
        .unwrap();
    let got = store.context_windows("claude", "a").await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got["opus"], 1_000_000);
    assert_eq!(got["claude-opus-5-5"], 1_000_000);
    assert_eq!(
        store.context_windows("claude", "b").await.unwrap()["opus"],
        5
    );
    assert!(
        store
            .context_windows("codex", "a")
            .await
            .unwrap()
            .is_empty()
    );
    let account = Account {
        id: "a".into(),
        provider: "claude".into(),
        label: "A".into(),
        home: PathBuf::from("/tmp/a"),
        api: None,
        egress: None,
        proxy: None,
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
    };
    store.insert_account(&account).await.unwrap();
    store.delete_account("a").await.unwrap();
    assert!(
        store
            .context_windows("claude", "a")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.context_windows("claude", "b").await.unwrap().len(), 1);
}

#[tokio::test]
async fn egress_records_survive_reopening_and_are_account_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("egress.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let record = EgressRecord {
        account: "work".into(),
        egress_ip: Some("192.0.2.1".into()),
        asn: Some("AS1".into()),
        country: Some("US".into()),
        at: Utc::now(),
    };
    store.insert_egress_record(&record).await.unwrap();
    store.close().await;
    let reopened = SqliteStore::open(&path).await.unwrap();
    assert_eq!(
        reopened.list_egress_records("work").await.unwrap(),
        vec![record]
    );
    assert!(
        reopened
            .list_egress_records("other")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rename_account_atomically_updates_account_egress_models_and_agents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rename.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: "old-id".into(),
        provider: "claude".into(),
        label: "Old".into(),
        home: PathBuf::from("/tmp/old-id"),
        created_at: Utc::now(),
    };
    store.insert_account(&account).await.unwrap();
    store
        .insert_egress_record(&EgressRecord {
            account: "old-id".into(),
            egress_ip: Some("198.51.100.1".into()),
            asn: None,
            country: Some("US".into()),
            at: Utc::now(),
        })
        .await
        .unwrap();
    store
        .record_unavailable_model("claude", "old-id", "claude-3-5", "quota")
        .await
        .unwrap();
    store
        .record_context_window("claude", "old-id", "opus", 1_000_000)
        .await
        .unwrap();
    let agent_id = AgentId::new();
    let now = Utc::now();
    let agent = Agent {
        node: None,
        id: agent_id,
        name: "w1".into(),
        name_source: NameSource::Chosen,
        plugin: "claude".into(),
        driver: None,
        model: None,
        role: Role::Worker,
        home: PathBuf::from("/tmp/w1"),
        cwd: PathBuf::from("/tmp/cwd"),
        config: serde_json::json!({ "account": "old-id", "extra": true }),
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        profile: Default::default(),
        topic: None,
        archived_at: None,
    };
    store.insert_agent(&agent).await.unwrap();

    let renamed = Account {
        id: "new-id".into(),
        label: "New".into(),
        home: PathBuf::from("/tmp/new-id"),
        ..account.clone()
    };
    store.rename_account("old-id", &renamed).await.unwrap();

    assert!(store.get_account("old-id").await.is_err());
    assert_eq!(store.get_account("new-id").await.unwrap().label, "New");
    assert_eq!(store.list_egress_records("new-id").await.unwrap().len(), 1);
    assert!(store.list_egress_records("old-id").await.unwrap().is_empty());
    assert_eq!(
        store
            .unavailable_model("claude", "new-id", "claude-3-5")
            .await
            .unwrap()
            .as_deref(),
        Some("quota")
    );
    assert_eq!(
        store.context_windows("claude", "new-id").await.unwrap()["opus"],
        1_000_000
    );
    assert!(
        store
            .context_windows("claude", "old-id")
            .await
            .unwrap()
            .is_empty()
    );
    let reloaded = store.get_agent(&AgentKey::Id(agent_id)).await.unwrap();
    assert_eq!(reloaded.config["account"], "new-id");
    assert_eq!(reloaded.config["extra"], true);
}

#[tokio::test]
async fn unavailable_model_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let store = SqliteStore::open(&path).await.unwrap();
    store
        .record_unavailable_model("plugin", "account", "model", "original error")
        .await
        .unwrap();
    store.close().await;
    let store = SqliteStore::open(&path).await.unwrap();
    assert_eq!(
        store
            .unavailable_model("plugin", "account", "model")
            .await
            .unwrap()
            .as_deref(),
        Some("original error")
    );
    assert_eq!(
        store
            .unavailable_model("plugin", "other", "model")
            .await
            .unwrap(),
        None
    );
    store
        .clear_unavailable_model("plugin", "account", "model")
        .await
        .unwrap();
    assert_eq!(
        store
            .unavailable_model("plugin", "account", "model")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn accounts_round_trip() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: "codex-main".into(),
        provider: "codex".into(),
        label: "main".into(),
        home: PathBuf::from("/home/u/.codex"),
        created_at: time_from(&Utc::now().to_rfc3339()).unwrap(),
    };
    store.insert_account(&account).await.unwrap();
    assert!(matches!(
        store.insert_account(&account).await,
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(store.get_account("codex-main").await.unwrap(), account);
    // A relay account keeps its endpoint, hint and model list, and no key.
    let relay = Account {
        api: Some(crossagents_core::AccountApi {
            base_url: "https://relay.example.com".into(),
            key_hint: Some("wxyz".into()),
            models: vec!["m1".into()],
        }),
        id: "claude-relay".into(),
        provider: "claude".into(),
        ..account.clone()
    };
    store.insert_account(&relay).await.unwrap();
    assert_eq!(store.get_account("claude-relay").await.unwrap(), relay);
    store.delete_account("claude-relay").await.unwrap();
    assert_eq!(store.list_accounts().await.unwrap(), vec![account]);
    store.delete_account("codex-main").await.unwrap();
    assert!(matches!(
        store.get_account("codex-main").await,
        Err(CoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn runs_and_tasks_round_trip() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let mut run = Run {
        origin_chat_id: Some(AgentId::new()),
        work_id: None,
        continuation: None,
        landed: None,
        lead_note: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        id: RunId::new(),
        title: "t".into(),
        request: "do things".into(),
        planner: AgentId::new(),
        status: RunStatus::Planning,
        config: RunConfig {
            worker: AgentId::new(),
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: vec![],
            policy: Default::default(),
        },
        repo: PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/x".into(),
        in_place: false,
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    };
    store.insert_run(&run).await.unwrap();
    run.status = RunStatus::Running;
    store.update_run(&run).await.unwrap();
    assert_eq!(store.get_run(run.id).await.unwrap(), run);
    assert_eq!(store.list_runs().await.unwrap(), vec![run.clone()]);

    let mut tasks = Vec::new();
    for key in ["a", "b"] {
        let task = Task {
            issuer: None,
            progress: None,
            handoffs: Vec::new(),
            parent: None,
            id: TaskId::new(),
            run_id: run.id,
            key: key.into(),
            title: key.into(),
            spec: TaskSpec {
                goal: "g".into(),
                ..Default::default()
            },
            depends_on: vec![],
            assignee: None,
            reviewer: None,
            worker_template: None,
            reviewer_template: None,
            worker_fresh: true,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status: TaskStatus::Pending,
            attempts: 0,
            runs: Vec::new(),
            nudges: 0,
            branch: None,
            worktree: None,
            report: TaskReport::default(),
            created_at: now,
            updated_at: now,
        };
        store.insert_task(&task).await.unwrap();
        tasks.push(task);
    }
    tasks[1].status = TaskStatus::Running;
    store.update_task(&tasks[1]).await.unwrap();
    assert_eq!(store.list_tasks(run.id).await.unwrap(), tasks);
    assert_eq!(store.get_task(tasks[1].id).await.unwrap(), tasks[1]);
    assert!(matches!(
        store.get_task(TaskId::new()).await,
        Err(CoreError::NotFound { .. })
    ));

    // A task's runs are part of its record: when each started, ended and how it went
    // They survive the round trip.
    let mut with_runs = tasks[0].clone();
    with_runs.runs.push(TaskRun {
        index: 1,
        started_at: now,
        ended_at: Some(now),
        outcome: TaskRunOutcome::Infrastructure,
        agent: Some(AgentId::new()),
        message: None,
        note: Some("request timed out".into()),
        retried: true,
    });
    store.update_task(&with_runs).await.unwrap();
    assert_eq!(store.get_task(with_runs.id).await.unwrap(), with_runs);
}

/// what the run owned goes with it; the log and other runs' things
/// stay; deleting it again says it is not there.
#[tokio::test]
async fn deleting_a_run_takes_its_tasks_items_and_notes() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    let run = Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        landed: None,
        lead_note: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        id: RunId::new(),
        title: "t".into(),
        request: "do things".into(),
        planner: AgentId::new(),
        status: RunStatus::Completed,
        config: RunConfig {
            worker: AgentId::new(),
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: vec![],
            policy: Default::default(),
        },
        repo: PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/x".into(),
        in_place: false,
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    };
    store.insert_run(&run).await.unwrap();
    let task = Task {
        issuer: None,
        progress: None,
        handoffs: Vec::new(),
        parent: None,
        id: TaskId::new(),
        run_id: run.id,
        key: "a".into(),
        title: "a".into(),
        spec: TaskSpec {
            goal: "g".into(),
            ..Default::default()
        },
        depends_on: vec![],
        assignee: None,
        reviewer: None,
        worker_template: None,
        reviewer_template: None,
        worker_fresh: true,
        worker_restore: false,
        worker_session: None,
        reviewer_session: None,
        model: None,
        effort: None,
        reviewer_fresh: true,
        status: TaskStatus::Merged,
        attempts: 0,
        runs: Vec::new(),
        nudges: 0,
        branch: None,
        worktree: None,
        report: TaskReport::default(),
        created_at: now,
        updated_at: now,
    };
    store.insert_task(&task).await.unwrap();
    let item = |id: &str, run_id: Option<RunId>| HumanItem {
        id: id.into(),
        kind: crossagents_core::HumanItemKind::Notice,
        from: run.planner,
        run_id,
        task_id: None,
        text: id.into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: crossagents_core::HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: now,
    };
    store
        .put_human_item(&item("about-the-run", Some(run.id)))
        .await
        .unwrap();
    store
        .put_human_item(&item("about-something-else", None))
        .await
        .unwrap();
    let note = |scope: NoteScope, run_id: Option<RunId>, key: &str| Note {
        scope,
        run_id,
        key: key.into(),
        text: key.into(),
        author: run.planner,
        updated_at: now,
    };
    store
        .put_note(&note(NoteScope::Run, Some(run.id), "progress"))
        .await
        .unwrap();
    store
        .put_note(&note(NoteScope::Team, None, "conventions"))
        .await
        .unwrap();

    store.delete_run(run.id).await.unwrap();

    assert!(matches!(
        store.get_run(run.id).await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(store.list_tasks(run.id).await.unwrap().is_empty());
    let items = store.list_human_items(true).await.unwrap();
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["about-something-else"],
        "{items:?}"
    );
    assert!(
        store
            .list_notes(NoteScope::Run, Some(run.id), "")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list_notes(NoteScope::Team, None, "")
            .await
            .unwrap()
            .len(),
        1,
        "a team note is not the run's"
    );
    // A run that is not there any more: NotFound, not a silent success.
    assert!(matches!(
        store.delete_run(run.id).await,
        Err(CoreError::NotFound { .. })
    ));
}

fn agent(name: &str) -> Agent {
    let created_at = time_from(&Utc::now().to_rfc3339()).unwrap();
    Agent {
        node: None,
        id: AgentId::new(),
        name_source: NameSource::Chosen,
        topic: None,
        archived_at: None,
        home: PathBuf::from("/tmp/work"),
        name: name.into(),
        plugin: "claude".into(),
        driver: None,
        model: Some("haiku".into()),
        role: Role::Worker,
        cwd: PathBuf::from("/tmp/work"),
        config: serde_json::json!({ "k": 1 }),
        status: AgentStatus::Stopped,
        created_at,
        updated_at: created_at,
        profile: AgentProfile::default(),
    }
}

#[tokio::test]
async fn agent_node_round_trips() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut remote = agent("remote");
    remote.node = Some("device-7".into());
    store.insert_agent(&remote).await.unwrap();
    store.insert_agent(&agent("local")).await.unwrap();

    let back = store
        .get_agent(&AgentKey::Name("remote".into()))
        .await
        .unwrap();
    assert_eq!(back.node.as_deref(), Some("device-7"));
    assert_eq!(back, remote);
    let local = store
        .get_agent(&AgentKey::Name("local".into()))
        .await
        .unwrap();
    assert_eq!(local.node, None);
}

#[tokio::test]
async fn agent_crud() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let alice = agent("alice");
    store.insert_agent(&alice).await.unwrap();
    store.insert_agent(&agent("bob")).await.unwrap();

    assert_eq!(
        store.get_agent(&AgentKey::Id(alice.id)).await.unwrap(),
        alice
    );
    assert_eq!(
        store
            .get_agent(&AgentKey::Name("alice".into()))
            .await
            .unwrap(),
        alice
    );
    let names: Vec<_> = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["alice", "bob"]);

    let card = AgentProfile {
        avatar: Some("🎨".into()),
        color: Some("rose".into()),
        ..alice.profile.clone()
    };
    store.update_agent_profile(alice.id, &card).await.unwrap();
    let carded = store.get_agent(&AgentKey::Id(alice.id)).await.unwrap();
    assert_eq!(carded.profile, card);
    assert!(matches!(
        store.update_agent_profile(AgentId::new(), &card).await,
        Err(CoreError::NotFound { .. })
    ));

    store
        .update_agent_status(alice.id, AgentStatus::Idle)
        .await
        .unwrap();
    let updated = store.get_agent(&AgentKey::Id(alice.id)).await.unwrap();
    assert_eq!(updated.status, AgentStatus::Idle);

    store.delete_agent(alice.id).await.unwrap();
    assert!(matches!(
        store.get_agent(&AgentKey::Id(alice.id)).await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.delete_agent(alice.id).await,
        Err(CoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn duplicate_name_conflicts() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    store.insert_agent(&agent("alice")).await.unwrap();
    assert!(matches!(
        store.insert_agent(&agent("alice")).await,
        Err(CoreError::Conflict(_))
    ));
}

#[tokio::test]
async fn events_are_sequenced_and_paged() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut seqs = Vec::new();
    for i in 0..5 {
        let kind = if i % 2 == 0 {
            EventKind::HubStopping
        } else {
            EventKind::HubStarted {
                version: i.to_string(),
            }
        };
        seqs.push(store.append_event(kind).await.unwrap().seq);
    }
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(store.latest_event_seq().await.unwrap(), seqs[4]);

    let page = store.events_since(seqs[1], 2).await.unwrap();
    assert_eq!(page.iter().map(|e| e.seq).collect::<Vec<_>>(), &seqs[2..4]);
    assert_eq!(page[0].kind, EventKind::HubStopping);
    assert_eq!(
        page[1].kind,
        EventKind::HubStarted {
            version: "3".into()
        }
    );
}

#[tokio::test]
async fn agent_events_uses_indexed_agent_id_across_event_kinds() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let alice = agent("alice");
    let bob = agent("bob");

    store
        .append_event(EventKind::HubStarted {
            version: "0.1".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentCreated {
            agent: alice.clone(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentCreated { agent: bob.clone() })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentSessionStarted {
            id: alice.id,
            session_id: "sess-a1".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::NoticeRecorded {
            id: alice.id,
            topic: "t".into(),
            line: "hello".into(),
            class: NoticeClass::Silent,
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::TaskStatusChanged {
            run_id: RunId::new(),
            id: TaskId::new(),
            key: "k1".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(alice.id),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::ReminderFired {
            owner: bob.id,
            reminder_id: "r1".into(),
            note: "ping".into(),
        })
        .await
        .unwrap();

    let alice_events = store.agent_events(alice.id, 0, 50).await.unwrap();
    assert_eq!(alice_events.len(), 4);
    assert!(
        alice_events
            .iter()
            .all(|e| e.kind.agent_id() == Some(alice.id))
    );
    assert_eq!(
        store.last_session_id(alice.id).await.unwrap().as_deref(),
        Some("sess-a1")
    );

    let after_first = store
        .agent_events(alice.id, alice_events[0].seq, 2)
        .await
        .unwrap();
    assert_eq!(after_first.len(), 2);
    assert_eq!(after_first[0].seq, alice_events[1].seq);

    let bob_events = store.agent_events(bob.id, 0, 50).await.unwrap();
    assert_eq!(bob_events.len(), 2);
}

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
        let init_sql = include_str!("../migrations/0001_init.sql");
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

#[tokio::test]
async fn data_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let alice = agent("alice");
    {
        let store = SqliteStore::open(&path).await.unwrap();
        store.insert_agent(&alice).await.unwrap();
        store
            .append_event(EventKind::AgentCreated {
                agent: alice.clone(),
            })
            .await
            .unwrap();
        store.close().await;
    }
    let store = SqliteStore::open(&path).await.unwrap();
    assert_eq!(store.list_agents().await.unwrap(), vec![alice.clone()]);
    let events = store.events_since(0, 10).await.unwrap();
    assert_eq!(events[0].kind, EventKind::AgentCreated { agent: alice });
    store.close().await;
}

fn finished_run() -> Run {
    let now = time_from(&Utc::now().to_rfc3339()).unwrap();
    Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        landed: None,
        lead_note: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        id: RunId::new(),
        title: "登录页改版".into(),
        request: "登录页改版：布局和错误提示文案。".into(),
        planner: AgentId::new(),
        status: RunStatus::Completed,
        config: RunConfig {
            worker: AgentId::new(),
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: vec![],
            policy: Default::default(),
        },
        repo: PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/login".into(),
        in_place: false,
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    }
}

fn history_of(run: &Run) -> RunHistory {
    RunHistory {
        run_id: run.id,
        work_id: run.work_id,
        repo: run.repo.clone(),
        title: run.title.clone(),
        request: run.request.clone(),
        status: run.status,
        summary: None,
        note: None,
        base_branch: run.base_branch.clone(),
        branch: run.branch.clone(),
        landed: None,
        tasks: vec![crossagents_core::HistoryTask {
            key: "a".into(),
            title: "布局与按钮".into(),
            assignee: Some("Rex".into()),
            model: Some("claude-haiku-4-5".into()),
            status: TaskStatus::Merged,
        }],
        merged_commits: vec!["c0ffee1".into()],
        created_at: run.created_at,
        ended_at: Some(run.updated_at),
        deleted: false,
    }
}

#[tokio::test]
async fn run_history_round_trip() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let run = finished_run();
    let mut history = history_of(&run);
    store.upsert_run_history(&history).await.unwrap();
    // Idempotent: the same run writes its record again, in place, with what it now says.
    history.summary = Some("两个按钮加好了。".into());
    let ended = history.ended_at.unwrap();
    history.ended_at = Some(ended + chrono::Duration::hours(1));
    store.upsert_run_history(&history).await.unwrap();

    let stored = store.list_run_history(None).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].summary.as_deref(), Some("两个按钮加好了。"));
    assert_eq!(stored[0].tasks, history.tasks);
    assert_eq!(stored[0].merged_commits, vec!["c0ffee1".to_owned()]);
    // The first time it ended is the one kept.
    assert_eq!(stored[0].ended_at, Some(ended));
    assert!(!stored[0].deleted);
    assert_eq!(
        store
            .list_run_history(Some(Path::new("/repo")))
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .list_run_history(Some(Path::new("/elsewhere")))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn deleting_a_run_keeps_its_history() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let run = finished_run();
    store.insert_run(&run).await.unwrap();
    store.upsert_run_history(&history_of(&run)).await.unwrap();

    store.delete_run(run.id).await.unwrap();
    assert!(matches!(
        store.get_run(run.id).await,
        Err(CoreError::NotFound { .. })
    ));
    let history = store
        .list_run_history(Some(Path::new("/repo")))
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].run_id, run.id);
    assert_eq!(history[0].title, run.title);
    assert!(history[0].deleted, "the run is gone, its record says so");
    // A write after the delete does not bring the run back.
    store.upsert_run_history(&history_of(&run)).await.unwrap();
    assert!(store.list_run_history(None).await.unwrap()[0].deleted);
}

#[tokio::test]
async fn session_search_indexes_english_cjk_streaming_chunks_and_filters() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = Utc::now();
    let make_agent = |name: &str, cwd: &str, archived: bool| Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: NameSource::Chosen,
        plugin: "codex-native".into(),
        driver: None,
        model: Some("gpt-5.4".into()),
        role: Role::Worker,
        cwd: PathBuf::from(cwd),
        home: PathBuf::from(cwd),
        node: None,
        status: AgentStatus::Idle,
        config: serde_json::Value::Null,
        profile: AgentProfile::default(),
        topic: None,
        archived_at: archived.then_some(now),
        created_at: now,
        updated_at: now,
    };
    let a1 = make_agent("alpha", "C:\\work\\proj-a", false);
    let a2 = make_agent("beta", "C:\\work\\proj-b", true);
    store.insert_agent(&a1).await.unwrap();
    store.insert_agent(&a2).await.unwrap();

    let m1 = MessageId::new();
    let m2 = MessageId::new();
    store
        .append_event(EventKind::AgentInput {
            id: a1.id,
            message_id: m1,
            text: "请帮我检查 WebRTC 分块传输音频的逻辑".into(),
            queued: false,
            queued_reason: None,
            from: Some(crossagents_core::MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentTurnStarted {
            id: a1.id,
            message_id: m1,
        })
        .await
        .unwrap();
    // Streamed output chunks should merge into one searchable document.
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "已生成语音回复，路径是 ".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "out/tts_demo.mp3，可以直接播放。".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentInput {
            id: a2.id,
            message_id: m2,
            text: "archived WebRTC note".into(),
            queued: false,
            queued_reason: None,
            from: Some(crossagents_core::MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
        })
        .await
        .unwrap();

    // English FTS5 trigram match
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            include_archived: false,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].agent_id, a1.id);
    assert_eq!(hits[0].message_id, Some(m1));
    assert_eq!(hits[0].role, "user");

    // Short 2-char Chinese substring match across merged streaming chunks
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "语音".into(),
            include_archived: false,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].role, "assistant");
    assert!(hits[0].snippet.contains("tts_demo.mp3"));

    // Include archived returns both sessions
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);

    // CWD filter matches normalized slash paths
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            cwd: Some("C:/work/proj-b".into()),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].agent_id, a2.id);

    // Special characters never break FTS5 syntax
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "\"tts_demo.mp3\" (OR)".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.len() <= 1);

    // Deleting an agent cleans up its search index rows
    store.delete_agent(a1.id).await.unwrap();
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "tts_demo".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.is_empty());
}

#[tokio::test]
async fn archive_work_round_trips() {
    use crossagents_core::{Work, WorkId};

    let store = SqliteStore::open_in_memory().await.unwrap();
    let created = Utc::now() - chrono::Duration::minutes(5);
    let work = Work {
        id: WorkId::new(),
        title: "Auth".into(),
        repo: PathBuf::from("/tmp/repo"),
        lead: AgentId::new(),
        team: vec![AgentId::new()],
        created_at: created,
        updated_at: created,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    assert_eq!(store.get_work(work.id).await.unwrap().archived_at, None);

    let archive_ts = time_from(&Utc::now().to_rfc3339()).unwrap();
    let archived = store.archive_work(work.id, Some(archive_ts)).await.unwrap();
    assert_eq!(archived.archived_at, Some(archive_ts));
    assert!(archived.updated_at > created);

    let loaded = store.get_work(work.id).await.unwrap();
    assert_eq!(loaded.archived_at, Some(archive_ts));
    assert_eq!(store.list_works().await.unwrap()[0].archived_at, Some(archive_ts));

    let restored = store.archive_work(work.id, None).await.unwrap();
    assert_eq!(restored.archived_at, None);
    assert_eq!(store.get_work(work.id).await.unwrap().archived_at, None);

    assert!(matches!(
        store.archive_work(WorkId::new(), Some(archive_ts)).await,
        Err(CoreError::NotFound { kind: "work", .. })
    ));
}

#[tokio::test]
async fn agent_updated_at_defaults_and_advances_on_activity() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut a = agent("nova");
    let past = time_from("2026-01-01T00:00:00Z").unwrap();
    a.created_at = past;
    a.updated_at = past;
    store.insert_agent(&a).await.unwrap();

    // NULL updated_at falls back to created_at on read.
    sqlx::query("UPDATE agents SET updated_at = NULL WHERE id = ?")
        .bind(a.id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    let fallback = store.get_agent(&AgentKey::Id(a.id)).await.unwrap();
    assert_eq!(fallback.updated_at, past);

    // Appending an AgentInput event bumps updated_at.
    let ev1 = store
        .append_event(EventKind::AgentInput {
            id: a.id,
            message_id: MessageId::new(),
            text: "hello".into(),
            queued: false,
            from: Some(crossagents_core::MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        })
        .await
        .unwrap();
    let after_input = store.get_agent(&AgentKey::Id(a.id)).await.unwrap();
    assert_eq!(after_input.updated_at, ev1.ts);
    assert!(after_input.updated_at > past);

    // Appending AgentTurnCompleted bumps updated_at again.
    let ev2 = store
        .append_event(EventKind::AgentTurnCompleted {
            id: a.id,
            message_id: MessageId::new(),
            stop_reason: crossagents_core::StopReason::EndTurn,
        })
        .await
        .unwrap();
    let after_turn = store.get_agent(&AgentKey::Id(a.id)).await.unwrap();
    assert_eq!(after_turn.updated_at, ev2.ts);
}
