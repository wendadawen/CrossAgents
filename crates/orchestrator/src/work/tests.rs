use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, Envelope, EventBus, LandMode, MessageId,
    MessageSource, Run, RunConfig, RunId, RunPolicy, RunStatus, Store, Task, TaskId,
    TaskReport, TaskSpec, TaskStatus, Work, WorkId,
};
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::engine::{Orchestrator, OrchestratorConfig};
use crate::host::AgentHost;
use crate::verify::Verifier;
use crate::workspace::{Synced, WorkspaceProvider};

#[derive(Default)]
struct TeamTestHost;

#[async_trait]
impl AgentHost for TeamTestHost {
    async fn send(&self, _: AgentId, _: MessageSource, _: String) -> Result<(), CoreError> {
        Ok(())
    }
    async fn send_envelope(
        &self,
        _: AgentId,
        _: Envelope,
        _: bool,
    ) -> Result<(), CoreError> {
        Ok(())
    }
    async fn interrupt(&self, _: AgentId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn withdraw(&self, _: AgentId, _: MessageId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn notify(
        &self,
        _: AgentId,
        _: &str,
        _: &str,
        _: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError> {
        Ok(())
    }
    async fn spawn_agent(&self, _: Agent) -> Result<Agent, CoreError> {
        Err(CoreError::Unsupported("spawn".into()))
    }
    async fn available_models(&self, _: &str) -> Result<Vec<String>, CoreError> {
        Ok(Vec::new())
    }
    fn denied_name_words(&self) -> Vec<String> {
        Vec::new()
    }
    async fn set_model(&self, _: AgentId, _: Option<String>) -> Result<Agent, CoreError> {
        Err(CoreError::Unsupported("model".into()))
    }
    async fn usage_report(&self, _: Option<RunId>) -> Result<Value, CoreError> {
        Ok(json!({}))
    }
    async fn archive_agent(&self, _: AgentId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn stop_agent(&self, _: AgentId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn place(&self, _: AgentId, _: &Path, _: bool) -> Result<(), CoreError> {
        Ok(())
    }
    async fn send_home(&self, _: AgentId) -> Result<bool, CoreError> {
        Ok(true)
    }
    async fn is_busy(&self, _: AgentId) -> bool {
        false
    }
    async fn can_move(&self, _: &Agent) -> bool {
        true
    }
}

#[derive(Default)]
struct BlockingWorkspaces {
    block_create: std::sync::atomic::AtomicBool,
    create_started: Notify,
    create_release: Notify,
}

#[async_trait]
impl WorkspaceProvider for BlockingWorkspaces {
    async fn versioned(&self, _: &Path) -> bool {
        true
    }
    async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
        Ok("main".into())
    }
    async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
        if self.block_create.load(std::sync::atomic::Ordering::SeqCst) {
            self.create_started.notify_one();
            self.create_release.notified().await;
        }
        Ok(())
    }
    async fn commit_all(&self, _: &Path, _: &str) -> Result<bool, CoreError> {
        Ok(false)
    }
    async fn diff_stat(&self, _: &Path, _: &str) -> Result<String, CoreError> {
        Ok(String::new())
    }
    async fn diff(&self, _: &Path, _: &str, _: &[String]) -> Result<String, CoreError> {
        Ok(String::new())
    }
    async fn branch_diff(&self, _: &Path, _: &str, _: &str) -> Result<String, CoreError> {
        Ok(String::new())
    }
    async fn merge(&self, _: &Path, _: &str, _: &str) -> Result<(), CoreError> {
        Ok(())
    }
    async fn land(
        &self,
        repo: &Path,
        _: &str,
        _: &str,
        _: LandMode,
        _: &str,
    ) -> Result<String, CoreError> {
        Ok(repo.display().to_string())
    }
    async fn checkout(&self, _: &Path, _: &str, _: &Path) -> Result<(), CoreError> {
        Ok(())
    }
    async fn sync_base(&self, _: &Path, _: &str) -> Result<Synced, CoreError> {
        Ok(Synced::UpToDate)
    }
    async fn remove(&self, _: &Path, _: &Path, _: Option<&str>) -> Result<(), CoreError> {
        Ok(())
    }
    async fn delete_branch(&self, _: &Path, _: &str) -> Result<(), CoreError> {
        Ok(())
    }
    async fn uncommitted(&self, _: &Path) -> Result<Vec<String>, CoreError> {
        Ok(Vec::new())
    }
    async fn head(&self, _: &Path) -> Result<String, CoreError> {
        Ok(String::new())
    }
}

struct NoChecks;

#[async_trait]
impl Verifier for NoChecks {
    async fn check(&self, _: &Path, _: &[String]) -> Vec<crossagents_core::CheckResult> {
        Vec::new()
    }
}

fn make_agent(name: &str, home: &Path) -> Agent {
    Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "mock".into(),
        driver: None,
        model: None,
        home: home.to_path_buf(),
        cwd: home.to_path_buf(),
        config: json!({}),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: None,
    }
}

async fn setup_team_fixture(
    block_create: bool,
) -> (
    tempfile::TempDir,
    Arc<dyn Store>,
    Arc<BlockingWorkspaces>,
    Arc<Orchestrator>,
    Work,
    Run,
    Task,
    Agent,
    Agent,
) {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
    let ws = Arc::new(BlockingWorkspaces::default());
    ws.block_create
        .store(block_create, std::sync::atomic::Ordering::SeqCst);
    let orchestrator = Orchestrator::new(
        store.clone(),
        Arc::new(EventBus::new(store.clone())),
        Arc::new(TeamTestHost),
        ws.clone(),
        Arc::new(NoChecks),
        OrchestratorConfig {
            worktrees: home.path().join("worktrees"),
            locks: home.path().join("locks"),
            shims: None,
            tool_dirs: Vec::new(),
            build_cache_limit: u64::MAX,
        },
    );
    let lead = make_agent("Ada", &repo);
    let ann = make_agent("Ann", &repo);
    let bob = make_agent("Bob", &repo);
    for a in [&lead, &ann, &bob] {
        store.insert_agent(a).await.unwrap();
    }
    let now = Utc::now();
    let work = Work {
        id: WorkId::new(),
        title: "team work".into(),
        repo: repo.clone(),
        lead: lead.id,
        team: vec![ann.id],
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let run = Run {
        origin_chat_id: None,
        work_id: Some(work.id),
        continuation: None,
        id: RunId::new(),
        title: "r".into(),
        request: "do it".into(),
        planner: lead.id,
        status: RunStatus::Running,
        config: RunConfig {
            worker: ann.id,
            reviewer: None,
            auto_approve: true,
            max_attempts: 2,
            team: vec![ann.id],
            policy: RunPolicy::default(),
        },
        repo,
        base_branch: "main".into(),
        branch: "crossagents/team".into(),
        in_place: false,
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: Vec::new(),
        lead_note: None,
        landed: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    };
    store.insert_run(&run).await.unwrap();
    let task = Task {
        id: TaskId::new(),
        run_id: run.id,
        key: "a".into(),
        title: "task a".into(),
        spec: TaskSpec {
            goal: "do a".into(),
            ..TaskSpec::default()
        },
        depends_on: Vec::new(),
        issuer: Some(lead.id),
        assignee: None,
        reviewer: None,
        worker_template: Some(bob.id),
        reviewer_template: None,
        worker_fresh: false,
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
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    store.insert_task(&task).await.unwrap();
    (home, store, ws, orchestrator, work, run, task, ann, bob)
}

#[tokio::test]
async fn set_work_team_returns_immediately_while_schedule_runs_in_background() {
    let (_home, store, ws, orchestrator, work, run, task, ann, bob) =
        setup_team_fixture(true).await;

    let started = std::time::Instant::now();
    let updated = orchestrator
        .set_work_team(work.id, vec![ann.id, bob.id], Some(bob.id))
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(updated.team, vec![ann.id, bob.id]);
    let stored_run = store.get_run(run.id).await.unwrap();
    assert_eq!(stored_run.config.team, vec![ann.id, bob.id]);
    assert_eq!(stored_run.config.worker, bob.id);

    // Background schedule reaches BlockingWorkspaces::create and finishes after release.
    tokio::time::timeout(Duration::from_secs(2), ws.create_started.notified())
        .await
        .expect("background schedule should start");
    ws.create_release.notify_one();

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let current = store.get_task(task.id).await.unwrap();
            if current.status == TaskStatus::Running {
                assert_eq!(current.assignee, Some(bob.id));
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("task should dispatch after schedule unblocks");
}

#[tokio::test]
async fn set_work_team_returns_immediately_even_when_run_lock_is_held() {
    let (_home, store, _ws, orchestrator, work, run, task, ann, bob) =
        setup_team_fixture(false).await;

    let guard = orchestrator.lock_run(run.id).await;
    let started = std::time::Instant::now();
    let updated = orchestrator
        .set_work_team(work.id, vec![ann.id, bob.id], Some(bob.id))
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(updated.team, vec![ann.id, bob.id]);
    assert_eq!(store.get_work(work.id).await.unwrap().team, vec![ann.id, bob.id]);

    drop(guard);

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let stored_run = store.get_run(run.id).await.unwrap();
            let current = store.get_task(task.id).await.unwrap();
            if stored_run.config.team == vec![ann.id, bob.id]
                && current.status == TaskStatus::Running
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background task should sync run config and dispatch once lock is released");
}

#[tokio::test]
async fn concurrent_team_updates_serialize_on_work_lock_and_preserve_members() {
    let (_home, store, _ws, orchestrator, work, run, _task, ann, bob) =
        setup_team_fixture(false).await;
    let c = make_agent("Cara", &work.repo);
    let d = make_agent("Dan", &work.repo);
    for a in [&c, &d] {
        store.insert_agent(a).await.unwrap();
    }

    let guard = orchestrator.lock_card(&format!("work:{}", work.id)).await;
    let o1 = orchestrator.clone();
    let o2 = orchestrator.clone();
    let o3 = orchestrator.clone();
    let work_id = work.id;
    let run_id = run.id;
    let c_clone = c.clone();
    let h1 = tokio::spawn(async move { o1.add_to_work_team(work_id, bob.id).await });
    let h2 = tokio::spawn(async move { o2.join_team(run_id, &c_clone).await });
    let h3 = tokio::spawn(async move { o3.add_to_work_team(work_id, d.id).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert_eq!(store.get_work(work.id).await.unwrap().team, vec![ann.id]);
    drop(guard);

    h1.await.unwrap().unwrap();
    h2.await.unwrap().unwrap();
    h3.await.unwrap().unwrap();

    let updated_work = store.get_work(work.id).await.unwrap();
    for id in [ann.id, bob.id, c.id, d.id] {
        assert!(updated_work.team.contains(&id), "missing {id} from work.team");
    }
    let updated_run = store.get_run(run.id).await.unwrap();
    for id in [ann.id, bob.id, c.id, d.id] {
        assert!(updated_run.config.team.contains(&id), "missing {id} from run.config.team");
    }
}
