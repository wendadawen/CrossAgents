use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Agent, AgentClaim, AgentId, AgentStatus, ClaimRole, CoreError, Envelope, EventBus, EventKind,
    LandMode, MessageId, MessageSource, Run, RunConfig, RunId, RunPolicy, RunStatus, SegmentPlan,
    Store, Task, TaskStatus,
};
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::engine::{Orchestrator, OrchestratorConfig};
use crate::host::AgentHost;
use crate::verify::Verifier;
use crate::workspace::{GitWorkspaces, Synced, WorkspaceProvider};

// ---------------------------------------------------------------------------------------
// Doubles

/// What a teammate was asked to do, in order.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Move {
    Segment(AgentId, PathBuf, SegmentPlan),
    Home(AgentId),
}

/// Records moves, messages and clones. Its agents move for real in the store, as the hub's do.
pub(super) struct RecordingHost {
    pub(super) store: Arc<dyn Store>,
    pub(super) moves: Mutex<Vec<Move>>,
    pub(super) sent: Mutex<Vec<(AgentId, String)>>,
    pub(super) notices: Mutex<Vec<String>>,
    pub(super) clones: std::sync::atomic::AtomicUsize,
    pub(super) busy: std::sync::atomic::AtomicBool,
    pub(super) queued: std::sync::atomic::AtomicBool,
    /// A driver that cannot resume a session in another directory (`move_cwd: false`).
    pub(super) pinned: std::sync::atomic::AtomicBool,
    /// What routing says to every dispatch (quota): as planned unless a test says otherwise.
    pub(super) route: std::sync::Mutex<crossagents_core::model::RouteDecision>,
}

impl RecordingHost {
    pub(super) fn route_to(&self, route: crossagents_core::model::Route) {
        *self.route.lock().unwrap() = crossagents_core::model::RouteDecision {
            route,
            ..Default::default()
        };
    }

    pub(super) async fn segments(&self) -> Vec<(AgentId, PathBuf, SegmentPlan)> {
        self.moves
            .lock()
            .await
            .iter()
            .filter_map(|m| match m {
                Move::Segment(a, d, p) => Some((*a, d.clone(), p.clone())),
                Move::Home(_) => None,
            })
            .collect()
    }

    pub(super) async fn sent_to(&self, agent: AgentId) -> Vec<String> {
        self.sent
            .lock()
            .await
            .iter()
            .filter(|(to, _)| *to == agent)
            .map(|(_, text)| text.clone())
            .collect()
    }
}

#[async_trait]
impl AgentHost for RecordingHost {
    async fn send(&self, agent: AgentId, _: MessageSource, text: String) -> Result<(), CoreError> {
        self.sent.lock().await.push((agent, text));
        Ok(())
    }
    async fn send_envelope(&self, agent: AgentId, e: Envelope, _: bool) -> Result<(), CoreError> {
        self.sent.lock().await.push((agent, e.text));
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
        line: &str,
        _: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError> {
        self.notices.lock().await.push(line.to_owned());
        Ok(())
    }
    async fn spawn_agent(&self, _: Agent) -> Result<Agent, CoreError> {
        Err(CoreError::Unsupported("nothing is recruited here".into()))
    }
    async fn available_models(&self, _: &str) -> Result<Vec<String>, CoreError> {
        Ok(Vec::new())
    }
    fn denied_name_words(&self) -> Vec<String> {
        Vec::new()
    }
    async fn set_model(&self, _: AgentId, _: Option<String>) -> Result<Agent, CoreError> {
        Err(CoreError::Unsupported("no models here".into()))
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
    async fn begin_segment(
        &self,
        agent: AgentId,
        dir: &Path,
        plan: &SegmentPlan,
    ) -> Result<(), CoreError> {
        self.store.update_agent_cwd(agent, dir).await?;
        self.moves
            .lock()
            .await
            .push(Move::Segment(agent, dir.to_path_buf(), plan.clone()));
        Ok(())
    }
    async fn send_home(&self, agent: AgentId) -> Result<bool, CoreError> {
        let record = self.store.get_agent(agent).await?;
        self.store.update_agent_cwd(agent, record.home()).await?;
        self.moves.lock().await.push(Move::Home(agent));
        Ok(true)
    }
    async fn is_busy(&self, _: AgentId) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn has_queued(&self, _: AgentId) -> bool {
        self.queued.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn can_move(&self, _: &Agent) -> bool {
        !self.pinned.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn route(
        &self,
        _: AgentId,
        _: &[AgentId],
        _: Option<AgentId>,
        _: crossagents_core::model::RouteMode,
    ) -> crossagents_core::model::RouteDecision {
        self.route.lock().unwrap().clone()
    }
}

pub(super) struct NoopWorkspaces;

#[async_trait]
impl WorkspaceProvider for NoopWorkspaces {
    async fn versioned(&self, _: &Path) -> bool {
        true
    }
    async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
        Ok("main".into())
    }
    async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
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
    async fn create_review(
        &self,
        _: &Path,
        _: &crate::workspace::ReviewWorkspace,
    ) -> Result<(), CoreError> {
        Ok(())
    }
    async fn validate_review(
        &self,
        _: &Path,
        _: &crate::workspace::ReviewWorkspace,
    ) -> Result<(), CoreError> {
        Ok(())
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
        Ok("fake-head".into())
    }
}

pub(super) struct NoChecks;

#[async_trait]
impl Verifier for NoChecks {
    async fn check(&self, _: &Path, _: &[String]) -> Vec<crossagents_core::CheckResult> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------------------
// A running run: a lead, two teammates (Rex, Max) and a reviewer (Ivy), and no tasks yet

pub(super) struct Fixture {
    pub(super) store: Arc<dyn Store>,
    pub(super) orchestrator: Arc<Orchestrator>,
    pub(super) host: Arc<RecordingHost>,
    pub(super) run: Run,
    pub(super) lead: Agent,
    pub(super) rex: Agent,
    pub(super) max: Agent,
    pub(super) ivy: Agent,
    pub(super) _home: tempfile::TempDir,
}

pub(super) fn agent(name: &str, home: &Path) -> Agent {
    Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "mock".into(),
        driver: None,
        model: Some("own-model".into()),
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

impl Fixture {
    pub(super) async fn new() -> Self {
        Self::with_workspaces(Arc::new(NoopWorkspaces)).await
    }

    pub(super) async fn with_git() -> Self {
        let f = Self::with_workspaces(Arc::new(GitWorkspaces)).await;
        let output = tokio::process::Command::new(crossagents_core::process::git_program())
            .args(["init", "-q", "-b", "main"])
            .current_dir(&f.run.repo)
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        std::fs::write(f.run.repo.join("README"), "base\n").unwrap();
        GitWorkspaces
            .commit_all(&f.run.repo, "base")
            .await
            .unwrap();
        GitWorkspaces
            .create(
                &f.run.repo,
                &f.run.branch,
                &f.run.base_branch,
                &f.orchestrator.integration_path(&f.run),
            )
            .await
            .unwrap();
        f
    }

    async fn with_workspaces(workspaces: Arc<dyn WorkspaceProvider>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let host = Arc::new(RecordingHost {
            store: store.clone(),
            moves: Mutex::default(),
            sent: Mutex::default(),
            notices: Mutex::default(),
            clones: Default::default(),
            busy: Default::default(),
            queued: Default::default(),
            pinned: Default::default(),
            route: Default::default(),
        });
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            host.clone(),
            workspaces,
            Arc::new(NoChecks),
            OrchestratorConfig {
                worktrees: home.path().join("worktrees"),
                locks: home.path().join("locks"),
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        let lead = agent("Ada", &repo);
        let rex = agent("Rex", &repo);
        let max = agent("Max", &repo);
        let ivy = agent("Ivy", &repo);
        for a in [&lead, &rex, &max, &ivy] {
            store.insert_team_agent(a).await.unwrap();
        }
        let run = Run {
            origin_chat_id: None,
            work_id: Some(crossagents_core::WorkId::new()),
            continuation: None,
            id: RunId::new(),
            title: "a run".into(),
            request: "build it".into(),
            planner: lead.id,
            status: RunStatus::Running,
            config: RunConfig {
                worker: rex.id,
                reviewer: None,
                auto_approve: true,
                max_attempts: 3,
                team: vec![rex.id, max.id, ivy.id],
                policy: RunPolicy::default(),
            },
            repo,
            base_branch: "main".into(),
            branch: "crossagents/run".into(),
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
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store.insert_work(&crossagents_core::Work {
            id: run.work_id.unwrap(),
            title: run.title.clone(),
            repo: run.repo.clone(),
            lead: run.planner,
            team: run.config.team.clone(),
            team_permission: None,
            created_at: run.created_at,
            updated_at: run.updated_at,
            archived_at: None,
        }).await.unwrap();
        store.insert_run(&run).await.unwrap();
        Self {
            store,
            orchestrator,
            host,
            run,
            lead,
            rex,
            max,
            ivy,
            _home: home,
        }
    }

    pub(super) async fn agents(&self) -> usize {
        self.store.list_agents().await.unwrap().len()
    }

    /// The public run tools require a live lead claim in the owning work group.
    pub(super) async fn claim_lead(&self) {
        self.orchestrator
            .claim(&self.lead, self.run.id, None, ClaimRole::Lead, false)
            .await
            .unwrap();
    }

    pub(super) async fn task_by_key(&self, key: &str) -> Task {
        self.store
            .list_tasks(self.run.id)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.key == key)
            .unwrap_or_else(|| panic!("no task {key}"))
    }

    /// Creates the tasks as the lead of the running run would (`task_create`), which starts
    /// what can start.
    pub(super) async fn create(&self, tasks: Value) -> Value {
        self.orchestrator
            .task_create(&self.lead, json!({ "tasks": tasks }))
            .await
            .unwrap()
    }

    /// Waits for the task to reach `status` (verification and reviews open in the background).
    pub(super) async fn until(&self, key: &str, status: TaskStatus) -> Task {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let task = self.task_by_key(key).await;
                if task.status == status {
                    return task;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("#{key} never became {status:?}"))
    }

    pub(super) async fn claim_of(&self, agent: AgentId) -> Option<AgentClaim> {
        self.store.claim_of(agent).await.unwrap()
    }

    pub(super) async fn events(&self) -> Vec<EventKind> {
        self.store
            .events_since(0, 10_000)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }
}

pub(super) fn spec(goal: &str, allow: &[&str]) -> Value {
    json!({ "goal": goal, "scope": { "allow": allow } })
}

/// The task `key` for `assignee`, writing `allow`.
pub(super) fn planned(key: &str, assignee: AgentId, allow: &[&str]) -> Value {
    json!({
        "key": key, "title": format!("task {key}"), "assignee": assignee,
        "spec": spec(&format!("do {key}"), allow),
    })
}

