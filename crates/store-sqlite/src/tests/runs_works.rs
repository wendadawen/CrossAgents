use std::path::{Path, PathBuf};

use chrono::Utc;
use crossagents_core::{
    AgentId, CoreError, HumanItem, HumanItemKind, HumanItemStatus, Note, NoteScope, Run,
    RunConfig, RunId, RunMode, RunStatus, Store, Task, TaskId, TaskReport, TaskRun,
    TaskRunOutcome, TaskSpec, TaskStatus, Work, WorkId,
};

use super::{finished_run, history_of};
use crate::{SqliteStore, time_from};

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
        mode: RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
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
        mode: RunMode::worktree(),
        note: None,
        plan: vec![],
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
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
        kind: HumanItemKind::Notice,
        from: run.planner,
        run_id,
        task_id: None,
        text: id.into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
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
        work_id: None,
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
            .list_notes(NoteScope::Run, Some(run.id), None, "")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list_notes(NoteScope::Team, None, None, "")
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
async fn archive_work_round_trips() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let created = Utc::now() - chrono::Duration::minutes(5);
    let lead = super::agent("Lead");
    let mate = super::agent("Mate");
    store.insert_team_agent(&lead).await.unwrap();
    store.insert_team_agent(&mate).await.unwrap();
    let work = Work {
        id: WorkId::new(),
        title: "Auth".into(),
        repo: PathBuf::from("/tmp/repo"),
        lead: lead.id,
        team: vec![mate.id],
        team_permission: None,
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
    assert_eq!(
        store.list_works().await.unwrap()[0].archived_at,
        Some(archive_ts)
    );

    let restored = store.archive_work(work.id, None).await.unwrap();
    assert_eq!(restored.archived_at, None);
    assert_eq!(store.get_work(work.id).await.unwrap().archived_at, None);

    assert!(matches!(
        store.archive_work(WorkId::new(), Some(archive_ts)).await,
        Err(CoreError::NotFound { kind: "work", .. })
    ));
}

#[tokio::test]
async fn work_permission_projection_is_shared_by_reads_and_config_writes() {
    use crossagents_core::{AgentClaim, ClaimRole, driver::TeamPermission};
    use crossagents_core::store::SessionIdentity;
    use serde_json::json;

    let store = SqliteStore::open_in_memory().await.unwrap();
    let lead = super::agent("lead");
    let worker = super::agent("worker");
    let solo = super::agent("solo");
    store.insert_team_agent(&lead).await.unwrap();
    store.insert_team_agent(&worker).await.unwrap();
    store.insert_agent(&solo).await.unwrap();
    let independent_config = json!({"permission": "bypass", "account": "original"});
    for id in [lead.id, worker.id, solo.id] {
        store
            .update_agent_config(id, &independent_config)
            .await
            .unwrap();
    }

    let now = Utc::now();
    let mut work = Work {
        id: WorkId::new(),
        title: "Permissions".into(),
        repo: lead.home.clone(),
        lead: lead.id,
        team: vec![worker.id],
        team_permission: Some(TeamPermission::Guard),
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let listed = store.list_agents().await.unwrap();
    assert_eq!(
        listed.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        ["lead", "solo", "worker"]
    );
    for (entry, choice) in listed.iter().zip(["bypass", "bypass", "guard"]) {
        assert_eq!(entry.config["permission"], choice);
        assert_eq!(*entry, store.get_agent(entry.id).await.unwrap());
    }
    let roster = store.roster_snapshot().await.unwrap();
    assert_eq!(roster.len(), listed.len());
    for ((entry, agent), identity) in roster.iter().zip(&listed).zip([
        SessionIdentity::Team(Some(work.id)), SessionIdentity::Solo, SessionIdentity::Team(Some(work.id)),
    ]) {
        assert_eq!(&entry.agent, agent);
        assert_eq!(entry.identity, identity);
        assert_eq!(entry.last_activity_at, None);
    }
    let mut snapshot = store.get_agent(worker.id).await.unwrap().config;
    snapshot["account"] = json!("O'Reilly");

    // A worker removed from the roster keeps using the Work policy until its claim ends.
    let mut run = finished_run();
    run.work_id = Some(work.id);
    run.planner = lead.id;
    run.config.worker = worker.id;
    run.status = RunStatus::Running;
    store.insert_run(&run).await.unwrap();
    let run_id = run.id;
    let claim = AgentClaim::new(worker.id, run_id, Some(TaskId::new()), ClaimRole::Worker, false);
    assert_eq!(store.claim_agent(&claim).await.unwrap(), None);
    work.team.clear();
    work.team_permission = Some(TeamPermission::Deny);
    store.update_work(&work).await.unwrap();
    store.update_agent_config(worker.id, &snapshot).await.unwrap();

    let projected = store.get_agent(worker.id).await.unwrap();
    assert_eq!(
        projected.config,
        json!({"permission": "deny", "account": "O'Reilly"})
    );
    assert_eq!(store.list_agents().await.unwrap().pop().unwrap(), projected);
    let worker_entry = store.roster_snapshot().await.unwrap().pop().unwrap();
    assert_eq!(worker_entry.agent, projected);
    assert_eq!(worker_entry.identity, SessionIdentity::Team(Some(work.id)));
    let stored: String = sqlx::query_scalar("SELECT config FROM agents WHERE id = ?")
        .bind(worker.id.to_string())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
        json!({"account": "O'Reilly"})
    );

    assert!(store.release_agent(worker.id, run_id).await.unwrap());
    assert_eq!(
        store.get_agent(worker.id).await.unwrap().config,
        json!({"account": "O'Reilly"})
    );
    let released = store.roster_snapshot().await.unwrap().pop().unwrap();
    assert_eq!(released.identity, SessionIdentity::Team(Some(work.id)));
    assert_eq!(released.agent.config, json!({"account": "O'Reilly"}));
    for id in [lead.id, solo.id, worker.id] {
        store
            .update_agent_config(id, &independent_config)
            .await
            .unwrap();
        assert_eq!(
            store.get_agent(id).await.unwrap().config,
            independent_config
        );
    }

    // An unresolved Work leaves a returning worker's local setting intact.
    work.team.push(worker.id);
    work.team_permission = None;
    store.update_work(&work).await.unwrap();
    assert_eq!(store.get_agent(worker.id).await.unwrap().config, independent_config);
    let permission: Option<String> = sqlx::query_scalar("SELECT team_permission FROM works WHERE id = ?")
        .bind(work.id.to_string())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(permission, None);

    // Explicit Default is still a shared choice, including across stale config writes.
    work.team_permission = Some(TeamPermission::Default);
    store.update_work(&work).await.unwrap();
    store.update_agent_config(worker.id, &snapshot).await.unwrap();
    let permission: Option<String> = sqlx::query_scalar("SELECT team_permission FROM works WHERE id = ?")
        .bind(work.id.to_string())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(permission.as_deref(), Some("default"));
    let stored: String = sqlx::query_scalar("SELECT config FROM agents WHERE id = ?")
        .bind(worker.id.to_string())
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&stored).unwrap(), json!({"account": "O'Reilly"}));
    assert_eq!(store.get_agent(worker.id).await.unwrap().config, json!({"account": "O'Reilly"}));
    assert_eq!(store.list_agents().await.unwrap().pop().unwrap().config, json!({"account": "O'Reilly"}));
}

#[tokio::test]
async fn work_roster_is_checked_when_a_new_claim_is_inserted() {
    use crossagents_core::{AgentClaim, ClaimRole};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claims.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let lead = super::agent("Lead");
    let member = super::agent("Rex");
    let spare = super::agent("Spare");
    let other_lead = super::agent("Other lead");
    let outsider = super::agent("Other Rex");
    for a in [&lead, &member, &spare, &other_lead, &outsider] {
        store.insert_team_agent(a).await.unwrap();
    }
    // Team agent names are globally unique; a duplicate name cannot create an identity.
    assert!(matches!(
        store.insert_team_agent(&super::agent("Rex")).await,
        Err(CoreError::Conflict(_))
    ));
    let now = Utc::now();
    let mut work = Work {
        id: WorkId::new(),
        title: "Current members".into(),
        repo: lead.home.clone(),
        lead: lead.id,
        team: vec![member.id, spare.id],
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    store.insert_work(&Work {
        id: WorkId::new(),
        lead: other_lead.id,
        team: vec![outsider.id],
        ..work.clone()
    }).await.unwrap();
    let mut run = finished_run();
    run.work_id = Some(work.id);
    run.planner = lead.id;
    run.config.worker = member.id;
    run.config.team = vec![member.id, spare.id];
    run.status = RunStatus::Running;
    store.insert_run(&run).await.unwrap();

    let active = AgentClaim::new(member.id, run.id, Some(TaskId::new()), ClaimRole::Worker, false);
    assert_eq!(store.claim_agent(&active).await.unwrap(), None);
    work.team.retain(|id| *id != member.id);
    store.update_work(&work).await.unwrap();
    assert_eq!(store.get_run(run.id).await.unwrap().config.team, run.config.team);
    store.close().await;

    // Reopening preserves the admitted claim. Once released, stale round config cannot
    // authorize another task or review.
    let reopened = SqliteStore::open(&path).await.unwrap();
    assert_eq!(reopened.claim_of(member.id).await.unwrap(), Some(active));
    assert!(reopened.release_agent(member.id, run.id).await.unwrap());
    for role in [ClaimRole::Worker, ClaimRole::Reviewer] {
        for id in [member.id, outsider.id] {
            let claim = AgentClaim::new(id, run.id, Some(TaskId::new()), role, false);
            assert!(matches!(reopened.claim_agent(&claim).await, Err(CoreError::Conflict(_))));
            assert_eq!(reopened.claim_of(id).await.unwrap(), None);
        }
    }
    let mut pending: Task = serde_json::from_value(serde_json::json!({
        "id": TaskId::new(), "run_id": run.id, "key": "pending", "title": "Pending",
        "spec": {"goal": "g"}, "worker_template": member.id,
        "status": "pending", "attempts": 0, "created_at": now, "updated_at": now,
    })).unwrap();
    reopened.insert_task(&pending).await.unwrap();
    let alternative = AgentClaim::new(spare.id, run.id, Some(pending.id), ClaimRole::Worker, false);
    // The intended member and the selected quota alternative are checked together.
    assert!(matches!(reopened.claim_agent(&alternative).await, Err(CoreError::Conflict(_))));
    pending.worker_template = None;
    reopened.update_task(&pending).await.unwrap();
    assert_eq!(reopened.claim_agent(&alternative).await.unwrap(), None);
    reopened.release_agent(spare.id, run.id).await.unwrap();

    for (id, role) in [(spare.id, ClaimRole::Worker), (lead.id, ClaimRole::Lead)] {
        let claim = AgentClaim::new(id, run.id, None, role, false);
        assert_eq!(reopened.claim_agent(&claim).await.unwrap(), None);
    }
}

#[tokio::test]
async fn missing_legacy_pending_time_stays_unknown_after_metadata_write() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut legacy = serde_json::to_value(finished_run()).unwrap();
    legacy.as_object_mut().unwrap().remove("pending_since");
    let mut run: Run = serde_json::from_value(legacy).unwrap();
    run.status = RunStatus::AwaitingApproval;
    assert!(run.pending_since.is_none());
    store.insert_run(&run).await.unwrap();
    run.updated_at = Utc::now() + chrono::Duration::minutes(1);
    run.note = Some("metadata changed".into());
    store.update_run(&run).await.unwrap();
    let stored = store.get_run(run.id).await.unwrap();
    assert_eq!(stored.updated_at, run.updated_at);
    assert!(stored.pending_since.is_none());
}
