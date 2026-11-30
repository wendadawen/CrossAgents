//! A teammate is one person with one conversation: a
//! task does not start an execution session of the teammate, the teammate itself moves into
//! the task's worktree in a new CLI session — a segment of its own — and goes home when the
//! task ends. These go through the orchestrator with a host that records what it is asked
//! (moves, sends, clones) and a fake workspace.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Agent, AgentClaim, AgentId, AgentKey, AgentStatus, ClaimRole, CoreError, Envelope, EventBus,
    EventKind, LandMode, MessageId, MessageSource, Role, Run, RunConfig, RunId, RunPolicy,
    RunStatus, SegmentPlan, SegmentSession, Store, Task, TaskId, TaskReport, TaskSpec, TaskStatus,
};
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::engine::{Approval, Orchestrator, OrchestratorConfig, TaskOverride};
use crate::host::AgentHost;
use crate::verify::Verifier;
use crate::workspace::{Synced, WorkspaceProvider};

// ---------------------------------------------------------------------------------------
// Doubles

/// What a teammate was asked to do, in order.
#[derive(Debug, Clone, PartialEq)]
enum Move {
    Segment(AgentId, PathBuf, SegmentPlan),
    Home(AgentId),
}

/// Records moves, messages and clones. Its agents move for real in the store, as the hub's do.
struct RecordingHost {
    store: Arc<dyn Store>,
    moves: Mutex<Vec<Move>>,
    sent: Mutex<Vec<(AgentId, String)>>,
    notices: Mutex<Vec<String>>,
    clones: std::sync::atomic::AtomicUsize,
    busy: std::sync::atomic::AtomicBool,
    /// A driver that cannot resume a session in another directory (`move_cwd: false`).
    pinned: std::sync::atomic::AtomicBool,
    /// What routing says to every dispatch (quota): as planned unless a test says otherwise.
    route: std::sync::Mutex<crate::host::RouteDecision>,
}

impl RecordingHost {
    fn route_to(&self, route: crate::host::Route) {
        *self.route.lock().unwrap() = crate::host::RouteDecision {
            route,
            ..Default::default()
        };
    }

    async fn segments(&self) -> Vec<(AgentId, PathBuf, SegmentPlan)> {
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

    async fn sent_to(&self, agent: AgentId) -> Vec<String> {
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
        let record = self.store.get_agent(&AgentKey::Id(agent)).await?;
        self.store.update_agent_cwd(agent, record.home()).await?;
        self.moves.lock().await.push(Move::Home(agent));
        Ok(true)
    }
    async fn is_busy(&self, _: AgentId) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn can_move(&self, _: &Agent) -> bool {
        !self.pinned.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn route(
        &self,
        _: AgentId,
        _: &[AgentId],
        _: Option<AgentId>,
        _: crate::host::RouteMode,
    ) -> crate::host::RouteDecision {
        self.route.lock().unwrap().clone()
    }
}

struct NoopWorkspaces;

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

// ---------------------------------------------------------------------------------------
// A running run: a lead, two teammates (Rex, Max) and a reviewer (Ivy), and no tasks yet

struct Fixture {
    store: Arc<dyn Store>,
    orchestrator: Arc<Orchestrator>,
    host: Arc<RecordingHost>,
    run: Run,
    lead: Agent,
    rex: Agent,
    max: Agent,
    ivy: Agent,
    _home: tempfile::TempDir,
}

fn agent(name: &str, role: Role, home: &Path) -> Agent {
    Agent {
        node: None,
        id: AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "mock".into(),
        driver: None,
        model: Some("own-model".into()),
        role,
        home: home.to_path_buf(),
        cwd: home.to_path_buf(),
        config: json!({}),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        profile: Default::default(),
        topic: None,
        archived_at: None,
    }
}

impl Fixture {
    async fn new() -> Self {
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
            pinned: Default::default(),
            route: Default::default(),
        });
        let orchestrator = Orchestrator::new(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            host.clone(),
            Arc::new(NoopWorkspaces),
            Arc::new(NoChecks),
            OrchestratorConfig {
                worktrees: home.path().join("worktrees"),
                locks: home.path().join("locks"),
                shims: None,
                tool_dirs: Vec::new(),
                max_nudges: 0,
                build_cache_limit: u64::MAX,
            },
        );
        let lead = agent("Ada", Role::Planner, &repo);
        let rex = agent("Rex", Role::Worker, &repo);
        let max = agent("Max", Role::Worker, &repo);
        let ivy = agent("Ivy", Role::Reviewer, &repo);
        for a in [&lead, &rex, &max, &ivy] {
            store.insert_agent(a).await.unwrap();
        }
        let run = Run {
            origin_chat_id: None,
            work_id: None,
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
                max_parallel: 2,
                max_attempts: 3,
                team: vec![rex.id, max.id, ivy.id],
                policy: RunPolicy::default(),
            },
            repo,
            base_branch: "main".into(),
            branch: "crossagents/run".into(),
            in_place: false,
            mode: None,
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
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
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

    async fn agents(&self) -> usize {
        self.store.list_agents().await.unwrap().len()
    }

    async fn task_by_key(&self, key: &str) -> Task {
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
    async fn create(&self, tasks: Value) -> Value {
        self.orchestrator
            .task_create(&self.lead, json!({ "tasks": tasks }))
            .await
            .unwrap()
    }

    /// Waits for the task to reach `status` (verification and reviews open in the background).
    async fn until(&self, key: &str, status: TaskStatus) -> Task {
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

    async fn claim_of(&self, agent: AgentId) -> Option<AgentClaim> {
        self.store.claim_of(agent).await.unwrap()
    }

    async fn events(&self) -> Vec<EventKind> {
        self.store
            .events_since(0, 10_000)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }
}

fn spec(goal: &str, allow: &[&str]) -> Value {
    json!({ "goal": goal, "scope": { "allow": allow } })
}

/// The task `key` for `assignee`, writing `allow`.
fn planned(key: &str, assignee: &str, allow: &[&str]) -> Value {
    json!({
        "key": key, "title": format!("task {key}"), "assignee": assignee,
        "spec": spec(&format!("do {key}"), allow),
    })
}

// ---------------------------------------------------------------------------------------
// Dispatch: the teammate itself, in a new session, in the task's worktree

#[tokio::test]
async fn a_task_goes_to_the_teammate_itself_in_a_new_session_in_its_worktree() {
    let f = Fixture::new().await;
    let before = f.agents().await;

    let out = f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    assert_eq!(out["not_started"], json!([]), "{out}");
    // Nobody was created or cloned: the teammate has the task.
    assert_eq!(f.agents().await, before);
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Running, "{task:?}");
    assert_eq!(task.assignee, Some(f.rex.id), "{task:?}");
    // It moved into the task's worktree, in a new CLI session (a clean context).
    let worktree = task.worktree.clone().expect("a worktree");
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    let (who, dir, plan) = &segments[0];
    assert_eq!(*who, f.rex.id);
    assert_eq!(*dir, worktree);
    assert_eq!(plan.session, SegmentSession::New);
    assert_eq!(plan.model, None, "no pick of the person: its own model");
    assert_eq!(
        f.store
            .get_agent(&AgentKey::Id(f.rex.id))
            .await
            .unwrap()
            .cwd,
        worktree
    );
    // Held for the task, as itself: not an execution session, so it is let go home.
    let claim = f.claim_of(f.rex.id).await.expect("held");
    assert_eq!(
        (claim.role, claim.task_id, claim.fresh),
        (ClaimRole::Worker, Some(task.id), false)
    );
    // The card names the teammate by its own name: that is where messages for it go.
    let card = task.handoffs.last().expect("a card");
    assert_eq!(
        (card.to, card.to_name.as_str(), card.fresh),
        (f.rex.id, "Rex", true)
    );
    assert!(card.template.is_none(), "{card:?}");
    let told = f.host.notices.lock().await.clone();
    assert!(
        told.iter().any(|n| n.contains("#a 交给 Rex")),
        "the lead is told who has it: {told:?}"
    );
    assert!(
        !told.iter().any(|n| n.contains("模板") || n.contains("w-")),
        "{told:?}"
    );
    // The segment began in its own event stream.
    let begun = f.events().await.into_iter().any(|e| {
        matches!(&e, EventKind::AgentSegmentStarted { id, key, role, .. }
            if *id == f.rex.id && key == "a" && *role == ClaimRole::Worker)
    });
    assert!(begun, "an agent.segment_started for Rex");
    // The opening message reached Rex itself.
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("do a")),
        "{:?}",
        f.host.sent.lock().await
    );
}

#[tokio::test]
async fn the_session_of_a_segment_is_written_on_the_task_and_rework_rejoins_it() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    let worktree = task.worktree.clone().unwrap();

    // The CLI session the segment runs in starts: it is the task's.
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    let task = f.task_by_key("a").await;
    assert_eq!(
        task.worker_session.as_deref(),
        Some("session-a"),
        "{task:?}"
    );

    // The teammate reports, and the lead sends it back after something moved it away.
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    f.until("a", TaskStatus::Passed).await;
    f.store
        .update_agent_cwd(f.rex.id, &f.run.repo)
        .await
        .unwrap();
    f.host.moves.lock().await.clear();
    f.store
        .append_event(EventKind::AgentSessionStarted {
            id: f.rex.id,
            session_id: "somewhere-else".into(),
        })
        .await
        .unwrap();
    let before = f.agents().await;

    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "once more" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Rework went to Rex, after it was put back in the worktree with the task's session id.
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    assert_eq!(segments[0].0, f.rex.id);
    assert_eq!(segments[0].1, worktree);
    assert_eq!(
        segments[0].2.session,
        SegmentSession::Resume("session-a".into())
    );
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("once more")),
        "the rework reaches the teammate itself"
    );
    assert_eq!(f.agents().await, before, "nobody was cloned for the rework");
}

#[tokio::test]
async fn a_rework_that_finds_the_teammate_where_it_was_moves_nothing() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    // The store says the same: its last session is the task's.
    f.store
        .append_event(EventKind::AgentSessionStarted {
            id: f.rex.id,
            session_id: "session-a".into(),
        })
        .await
        .unwrap();
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    f.until("a", TaskStatus::Passed).await;
    f.host.moves.lock().await.clear();

    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "again" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    assert!(f.host.moves.lock().await.is_empty(), "it is there already");
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("again"))
    );
}

// ---------------------------------------------------------------------------------------
// One task at a time: a busy teammate makes the next task wait

#[tokio::test]
async fn a_second_task_for_a_busy_teammate_waits_until_it_is_free() {
    let f = Fixture::new().await;
    f.create(json!([
        planned("a", "Rex", &["a/"]),
        planned("b", "Rex", &["b/"])
    ]))
    .await;
    f.orchestrator.drain_relays().await;

    let a = f.task_by_key("a").await;
    let b = f.task_by_key("b").await;
    assert_eq!(a.status, TaskStatus::Running, "{a:?}");
    assert_eq!(b.status, TaskStatus::Pending, "b waits for Rex: {b:?}");
    assert_eq!(f.host.segments().await.len(), 1);

    // Another teammate is free: its task starts at once.
    f.create(json!([planned("c", "Max", &["c/"])])).await;
    assert_eq!(f.task_by_key("c").await.status, TaskStatus::Running);

    // Rex's task ends (cancelled by the lead): it goes home, and b starts with it.
    f.orchestrator
        .task_cancel(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;
    let moves = f.host.moves.lock().await.clone();
    let home = moves
        .iter()
        .position(|m| *m == Move::Home(f.rex.id))
        .expect("Rex went home");
    let again = moves
        .iter()
        .rposition(|m| matches!(m, Move::Segment(who, _, _) if *who == f.rex.id))
        .expect("and began another segment");
    assert!(home < again, "home first, then the next task: {moves:?}");
    let b = f.task_by_key("b").await;
    assert_eq!(b.status, TaskStatus::Running, "{b:?}");
    assert_eq!(b.assignee, Some(f.rex.id));
    // Its own new session in its own worktree.
    assert_ne!(b.worktree, f.task_by_key("a").await.worktree);
    let segments = f.host.segments().await;
    let last = segments.last().unwrap();
    assert_eq!(
        (last.0, last.2.session.clone()),
        (f.rex.id, SegmentSession::New)
    );
}

#[tokio::test]
async fn a_task_whose_teammate_is_held_elsewhere_stays_pending_and_says_why() {
    let f = Fixture::new().await;
    // Max is held by something else (another run, say): the scheduler does not know.
    let other = Run {
        id: RunId::new(),
        status: RunStatus::Completed,
        ..f.run.clone()
    };
    f.store.insert_run(&other).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            f.max.id,
            other.id,
            None,
            ClaimRole::Lead,
            false,
        ))
        .await
        .unwrap();

    let out = f.create(json!([planned("a", "Max", &["a/"])])).await;

    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Pending, "{task:?}");
    assert!(
        task.progress
            .as_deref()
            .is_some_and(|p| p.starts_with("not started: ") && p.contains("Max")),
        "{task:?}"
    );
    assert_eq!(
        out["not_started"].as_array().map(Vec::len),
        Some(1),
        "{out}"
    );
    assert!(f.host.segments().await.is_empty());
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------------------
// The review is a segment of the reviewer, not a clone

#[tokio::test]
async fn a_review_is_done_by_the_reviewer_itself_in_a_new_session() {
    let f = Fixture::new().await;
    f.create(json!([json!({
        "key": "a", "title": "task a", "assignee": "Rex", "reviewer": "Ivy",
        "spec": spec("do a", &["a/"]),
    })]))
    .await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    let before = f.agents().await;

    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    let task = f.until("a", TaskStatus::Reviewing).await;
    f.orchestrator.drain_relays().await;
    assert_eq!(task.reviewer, Some(f.ivy.id), "{task:?}");
    assert_eq!(f.agents().await, before, "no reviewer was cloned");
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let ivy = f
        .host
        .segments()
        .await
        .into_iter()
        .find(|(who, ..)| *who == f.ivy.id);
    let (_, dir, plan) = ivy.expect("Ivy moved into the task's worktree");
    assert_eq!(Some(dir), task.worktree);
    assert_eq!(plan.session, SegmentSession::New);
    let claim = f.claim_of(f.ivy.id).await.expect("held");
    assert_eq!((claim.role, claim.fresh), (ClaimRole::Reviewer, false));
    assert!(
        f.host
            .sent_to(f.ivy.id)
            .await
            .iter()
            .any(|t| t.contains("Review branch"))
    );
    // The worker stays on its task while it is reviewed: it answers the review itself.
    assert_eq!(
        f.claim_of(f.rex.id).await.map(|c| c.role),
        Some(ClaimRole::Worker)
    );

    // The reviewer's session is the review's.
    f.orchestrator
        .note_session(f.ivy.id, "review-session".into())
        .await;
    assert_eq!(
        f.task_by_key("a").await.reviewer_session.as_deref(),
        Some("review-session")
    );
}

#[tokio::test]
async fn a_review_waits_for_a_reviewer_that_is_busy_and_opens_when_it_is_free() {
    let f = Fixture::new().await;
    // Ivy is busy with a task of another run.
    let other = Run {
        id: RunId::new(),
        status: RunStatus::Completed,
        ..f.run.clone()
    };
    f.store.insert_run(&other).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            f.ivy.id,
            other.id,
            Some(TaskId::new()),
            ClaimRole::Reviewer,
            false,
        ))
        .await
        .unwrap();
    f.create(json!([json!({
        "key": "a", "title": "task a", "assignee": "Rex", "reviewer": "Ivy",
        "spec": spec("do a", &["a/"]),
    })]))
    .await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();

    let waiting = f.until("a", TaskStatus::Passed).await;
    assert!(
        waiting
            .progress
            .as_deref()
            .is_some_and(|p| p.starts_with("review waits: ")),
        "{waiting:?}"
    );

    // Ivy is free: the run moves on and the review opens.
    f.store.release_agent(f.ivy.id, other.id).await.unwrap();
    let mut run = f.store.get_run(f.run.id).await.unwrap();
    f.orchestrator.schedule(&mut run).await.unwrap();
    let opened = f.until("a", TaskStatus::Reviewing).await;
    assert_eq!(opened.reviewer, Some(f.ivy.id));
    assert!(opened.progress.is_none(), "{opened:?}");
}

// ---------------------------------------------------------------------------------------
// The end of a segment: home, and said in the teammate's event stream

#[tokio::test]
async fn a_segment_ends_when_its_task_does_and_the_teammate_goes_home() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;

    f.orchestrator
        .task_cancel(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();

    assert!(f.claim_of(f.rex.id).await.is_none(), "let go");
    assert!(f.host.moves.lock().await.contains(&Move::Home(f.rex.id)));
    let rex = f.store.get_agent(&AgentKey::Id(f.rex.id)).await.unwrap();
    assert_eq!(rex.cwd, f.run.repo, "home");
    assert!(
        rex.archived_at.is_none(),
        "a teammate is never archived for a task"
    );
    let ended = f.events().await.into_iter().find_map(|e| match e {
        EventKind::AgentSegmentEnded {
            id,
            key,
            title,
            status,
            session_id,
            ..
        } if id == f.rex.id => Some((key, title, status, session_id)),
        _ => None,
    });
    assert_eq!(
        ended,
        Some((
            "a".into(),
            task.title.clone(),
            TaskStatus::Cancelled,
            Some("session-a".into())
        ))
    );
}

// ---------------------------------------------------------------------------------------
// `fresh: false`: the conversation the teammate has now

#[tokio::test]
async fn fresh_false_takes_the_teammates_current_conversation_into_the_task() {
    let f = Fixture::new().await;
    f.create(json!([json!({
        "key": "a", "title": "task a", "assignee": "Rex", "fresh": false,
        "spec": spec("do a", &["a/"]),
    })]))
    .await;
    f.orchestrator.drain_relays().await;

    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    assert_eq!(segments[0].2.session, SegmentSession::Keep);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.rex.id));
    assert!(!task.handoffs.last().unwrap().fresh);
    let told = f.host.notices.lock().await.clone();
    assert!(
        told.iter()
            .any(|n| n.contains("#a 交给 Rex") && n.contains("当前的对话")),
        "{told:?}"
    );
}

// ---------------------------------------------------------------------------------------
// Only the work group's teammates take tasks

#[tokio::test]
async fn a_task_cannot_be_given_to_someone_outside_the_team() {
    let f = Fixture::new().await;
    let stranger = agent("Zed", Role::Worker, &f.run.repo);
    f.store.insert_agent(&stranger).await.unwrap();

    let err = f
        .orchestrator
        .task_create(&f.lead, json!({ "tasks": [planned("a", "Zed", &["a/"])] }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no teammate named"), "{err}");
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());

    // task_assign too.
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    let err = f
        .orchestrator
        .task_assign(&f.lead, json!({ "task": "a", "to": "Zed" }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not on this run's team"), "{err}");
}

#[tokio::test]
async fn task_assign_moves_a_started_task_to_another_teammate_without_cloning() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let before = f.agents().await;

    f.orchestrator
        .task_assign(
            &f.lead,
            json!({ "task": "a", "to": "Max", "reason": "Rex is needed elsewhere" }),
        )
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.max.id), "{task:?}");
    assert_eq!(f.agents().await, before);
    // Rex went home; Max moved into the same worktree in a new session.
    assert!(f.host.moves.lock().await.contains(&Move::Home(f.rex.id)));
    assert!(f.claim_of(f.rex.id).await.is_none());
    let segments = f.host.segments().await;
    let max = segments
        .iter()
        .find(|(who, ..)| *who == f.max.id)
        .expect("Max moved in");
    assert_eq!(Some(max.1.clone()), task.worktree);
    assert_eq!(max.2.session, SegmentSession::New);
    let card = task.handoffs.last().unwrap();
    assert_eq!((card.to, card.to_name.as_str()), (f.max.id, "Max"));
}

// ---------------------------------------------------------------------------------------
// The person's pick at approval applies to the segment only

fn approval_plan() -> Vec<crossagents_core::PlannedTask> {
    let task = |key: &str, assignee: &str| crossagents_core::PlannedTask {
        key: key.into(),
        title: format!("task {key}"),
        spec: TaskSpec {
            goal: format!("do {key}"),
            scope: crossagents_core::Scope {
                allow: vec![format!("{key}/")],
                ..Default::default()
            },
            ..TaskSpec::default()
        },
        depends_on: Vec::new(),
        assignee: Some(assignee.into()),
        reviewer: None,
        fresh: true,
        restore: false,
        reviewer_fresh: true,
    };
    vec![task("a", "Rex"), task("b", "Max")]
}

async fn awaiting_approval(f: &Fixture) -> Run {
    let mut run = f.store.get_run(f.run.id).await.unwrap();
    run.status = RunStatus::AwaitingApproval;
    run.plan = approval_plan();
    f.store.update_run(&run).await.unwrap();
    run
}

#[tokio::test]
async fn a_model_and_effort_picked_at_approval_apply_to_that_task_only() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    let before = f.agents().await;

    f.orchestrator
        .approve(
            f.run.id,
            Approval {
                overrides: vec![(
                    "a".into(),
                    TaskOverride {
                        model: Some("big-model".into()),
                        effort: Some("High".into()),
                    },
                )],
                ..Approval::default()
            },
        )
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Written on the task, not on any agent; nobody was created for the pick.
    assert_eq!(f.agents().await, before);
    let a = f.task_by_key("a").await;
    assert_eq!(
        (a.model.as_deref(), a.effort.as_deref()),
        (Some("big-model"), Some("high"))
    );
    let b = f.task_by_key("b").await;
    assert_eq!((b.model, b.effort), (None, None));
    // Rex's segment runs on the pick; Max's on its own.
    let segments = f.host.segments().await;
    let rex = segments.iter().find(|(who, ..)| *who == f.rex.id).unwrap();
    assert_eq!(
        (rex.2.model.as_deref(), rex.2.effort.as_deref()),
        (Some("big-model"), Some("high"))
    );
    let max = segments.iter().find(|(who, ..)| *who == f.max.id).unwrap();
    assert_eq!((max.2.model.clone(), max.2.effort.clone()), (None, None));
    // The lead hears it as a change of the person's.
    let told = f.host.notices.lock().await.join("\n");
    assert!(
        told.contains("#a runs on model big-model and reasoning effort high for this task only"),
        "{told}"
    );
    // The teammate's own setting is untouched on the record: the pick is the segment's.
    let rex = f.store.get_agent(&AgentKey::Id(f.rex.id)).await.unwrap();
    assert_eq!(rex.model.as_deref(), Some("own-model"));
}

#[tokio::test]
async fn the_pick_of_a_task_does_not_follow_it_to_another_teammate() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    f.orchestrator
        .approve(
            f.run.id,
            Approval {
                overrides: vec![(
                    "a".into(),
                    TaskOverride {
                        model: Some("big-model".into()),
                        effort: None,
                    },
                )],
                ..Approval::default()
            },
        )
        .await
        .unwrap();
    f.orchestrator
        .task_assign(&f.lead, json!({ "task": "b", "to": "Rex" }))
        .await
        .ok();
    // a goes to Ivy (the reviewer is a teammate too): the pick was for Rex.
    f.orchestrator
        .task_assign(&f.lead, json!({ "task": "a", "to": "Ivy" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    let a = f.task_by_key("a").await;
    assert_eq!((a.model.clone(), a.assignee), (None, Some(f.ivy.id)));
    let segments = f.host.segments().await;
    let ivy = segments.iter().find(|(who, ..)| *who == f.ivy.id).unwrap();
    assert_eq!(ivy.2.model, None);
}

#[tokio::test]
async fn approving_with_someone_outside_the_team_is_refused_and_nobody_is_created() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    let stranger = agent("Zed", Role::Worker, &f.run.repo);
    f.store.insert_agent(&stranger).await.unwrap();
    let before = f.agents().await;

    let err = f
        .orchestrator
        .approve(
            f.run.id,
            Approval {
                assignees: vec![("a".into(), Some(stranger.id))],
                ..Approval::default()
            },
        )
        .await
        .unwrap_err();

    assert!(err.to_string().contains("not on this run's team"), "{err}");
    assert_eq!(f.agents().await, before);
    assert_eq!(
        f.store.get_run(f.run.id).await.unwrap().status,
        RunStatus::AwaitingApproval
    );
}

// ---------------------------------------------------------------------------------------
// Tasks that were running before keep their execution sessions

/// A task from before: its worker is an execution session cloned from Rex and held as such.
async fn legacy_task(f: &Fixture, status: TaskStatus) -> (Task, Agent) {
    let mut clone = agent("w-abc123-old", Role::Worker, &f.run.repo);
    clone.config = json!({ "cloned_from": f.rex.id.to_string(), "cloned_for": "old" });
    clone.cwd = f.run.repo.join("old-worktree");
    f.store.insert_agent(&clone).await.unwrap();
    let task = Task {
        id: TaskId::new(),
        run_id: f.run.id,
        key: "old".into(),
        title: "task old".into(),
        spec: TaskSpec {
            goal: "do old".into(),
            scope: crossagents_core::Scope {
                allow: vec!["old/".into()],
                ..Default::default()
            },
            ..TaskSpec::default()
        },
        depends_on: Vec::new(),
        issuer: Some(f.lead.id),
        assignee: Some(clone.id),
        reviewer: None,
        worker_template: Some(f.rex.id),
        reviewer_template: None,
        worker_fresh: true,
        worker_restore: false,
        worker_session: None,
        reviewer_session: None,
        model: None,
        effort: None,
        reviewer_fresh: true,
        status,
        attempts: 1,
        runs: Vec::new(),
        escalated: false,
        nudges: 0,
        branch: Some("crossagents/run-old".into()),
        worktree: Some(f.run.repo.join("old-worktree")),
        report: TaskReport::default(),
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    f.store.insert_task(&task).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            clone.id,
            f.run.id,
            Some(task.id),
            ClaimRole::Worker,
            true,
        ))
        .await
        .unwrap();
    (task, clone)
}

#[tokio::test]
async fn a_task_running_in_an_old_execution_session_is_finished_by_it() {
    let f = Fixture::new().await;
    let (task, clone) = legacy_task(&f, TaskStatus::Passed).await;
    let before = f.agents().await;

    // Sent back: the same execution session gets it, where it is. Nobody moves.
    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "old", "notes": "fix it" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    assert!(
        f.host
            .sent_to(clone.id)
            .await
            .iter()
            .any(|t| t.contains("fix it"))
    );
    assert!(
        f.host.moves.lock().await.is_empty(),
        "{:?}",
        f.host.moves.lock().await
    );
    assert_eq!(f.agents().await, before);
    let after = f.store.get_task(task.id).await.unwrap();
    assert_eq!(
        (after.assignee, after.status),
        (Some(clone.id), TaskStatus::Running)
    );
    assert!(after.worker_session.is_none());

    // It ends as it always did: the execution session is archived, nobody else is touched.
    f.orchestrator
        .task_cancel(&f.lead, json!({ "task": "old" }))
        .await
        .unwrap();
    assert!(f.claim_of(clone.id).await.is_none());
    assert!(
        !f.host.moves.lock().await.contains(&Move::Home(clone.id)),
        "an execution session is archived, not sent home"
    );
    // No segment was announced for it, either.
    assert!(
        !f.events()
            .await
            .iter()
            .any(|e| matches!(e, EventKind::AgentSegmentEnded { id, .. } if *id == clone.id))
    );
}

#[tokio::test]
async fn a_new_task_for_the_teammate_of_an_old_one_does_not_wait_for_the_old_session() {
    let f = Fixture::new().await;
    let (_, clone) = legacy_task(&f, TaskStatus::Running).await;
    // Rex is only the template of the running execution session: free for a new task.
    f.create(json!([planned("new", "Rex", &["new/"])])).await;
    f.orchestrator.drain_relays().await;

    let new = f.task_by_key("new").await;
    // The old task's scope is "old/", the new one's "new/": they run side by side.
    assert_eq!(new.status, TaskStatus::Running, "{new:?}");
    assert_eq!(new.assignee, Some(f.rex.id));
    let old = f.task_by_key("old").await;
    assert_eq!(
        (old.assignee, old.status),
        (Some(clone.id), TaskStatus::Running)
    );
}

// ---------------------------------------------------------------------------------------
// Quota: another login of the vendor, else another teammate, else the task waits

#[tokio::test]
async fn a_spent_account_gives_the_segment_another_login_of_the_same_vendor() {
    let f = Fixture::new().await;
    f.host.route_to(crate::host::Route::Account {
        account: "second".into(),
        reason: "runs on account second instead: account first is spent".into(),
    });
    let before = f.agents().await;

    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    // Rex itself, on the other account for this segment: nobody is cloned.
    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.rex.id), "{task:?}");
    let segments = f.host.segments().await;
    assert_eq!(segments[0].2.account.as_deref(), Some("second"));
    assert_eq!(segments[0].2.session, SegmentSession::New);
    assert!(
        task.progress
            .as_deref()
            .is_some_and(|p| p.contains("account second")),
        "{task:?}"
    );
}

#[tokio::test]
async fn with_no_account_left_the_task_goes_to_another_teammate_with_a_card() {
    let f = Fixture::new().await;
    f.host.route_to(crate::host::Route::Teammate {
        agent: f.max.id,
        reason: "given to Max instead: Rex's account is out of quota".into(),
    });
    let before = f.agents().await;

    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.max.id), "{task:?}");
    assert_eq!(
        task.worker_template,
        Some(f.max.id),
        "the scheduler counts Max as occupied"
    );
    let card = task.handoffs.last().unwrap();
    assert_eq!((card.to, card.template.as_deref()), (f.max.id, Some("Rex")));
    assert!(
        card.reason
            .as_deref()
            .is_some_and(|r| r.contains("given to Max")),
        "{card:?}"
    );
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let told = f.host.notices.lock().await.join("\n");
    assert!(
        told.contains("#a 交给 Max") && told.contains("原定 Rex"),
        "{told}"
    );
}

#[tokio::test]
async fn with_nothing_left_anywhere_the_task_waits_and_says_why() {
    let f = Fixture::new().await;
    f.host.route_to(crate::host::Route::Exhausted {
        reason: "account first is spent; no other account or teammate has quota left".into(),
    });
    let before = f.agents().await;

    let out = f.create(json!([planned("a", "Rex", &["a/"])])).await;

    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Pending, "{task:?}");
    assert!(
        task.progress.as_deref().is_some_and(
            |p| p.starts_with("not started: ") && p.contains("no other account or teammate")
        ),
        "{task:?}"
    );
    assert_eq!(
        out["not_started"].as_array().map(Vec::len),
        Some(1),
        "{out}"
    );
    assert!(f.host.segments().await.is_empty());
    assert!(
        f.claim_of(f.rex.id).await.is_none(),
        "nothing is held for a task that waits"
    );
}

#[tokio::test]
async fn a_worker_that_hits_its_limit_goes_on_in_a_new_session_on_the_other_account() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", "Rex", &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    f.host.route_to(crate::host::Route::Account {
        account: "second".into(),
        reason: "runs on account second instead: account first hit its limit".into(),
    });
    let before = f.agents().await;

    f.orchestrator
        .rate_limited(f.rex.id, "5h window")
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Rex went home and came back for the same task in a new session on the other account.
    assert_eq!(f.agents().await, before);
    let after = f.task_by_key("a").await;
    assert_eq!(
        (after.assignee, after.status),
        (Some(f.rex.id), TaskStatus::Running),
        "{after:?}"
    );
    assert!(after.worker_session.is_none(), "a new session: {after:?}");
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 2, "{segments:?}");
    assert_eq!(segments[1].1, task.worktree.clone().unwrap());
    assert_eq!(segments[1].2.account.as_deref(), Some("second"));
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        after.handoffs.last().unwrap().kind,
        crossagents_core::HandoffKind::Reroute
    );
}

#[tokio::test]
async fn a_lead_that_cannot_move_opens_a_new_session_in_the_run_checkout_and_goes_home() {
    let f = Fixture::new().await;
    f.host
        .pinned
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // A planner with a conversation of its own (not a new one): Max, free.
    let dir = f.orchestrator.integration_path(&f.run);
    let (lead, copied) = f
        .orchestrator
        .lead_in(&f.max, f.run.id, &dir)
        .await
        .expect("the lead opens a segment instead of waiting");
    assert!(!copied, "no copy of it is made");
    assert_eq!(lead.id, f.max.id);
    assert_eq!(f.agents().await, 4, "no agent was added");
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].0, f.max.id);
    assert_eq!(segments[0].1, dir);
    assert_eq!(segments[0].2.session, SegmentSession::New);
    let claim = f.claim_of(f.max.id).await.expect("held for the run");
    assert_eq!(claim.run_id, f.run.id);
    assert_eq!(claim.role, ClaimRole::Lead);
    assert!(!claim.fresh);
    // The run lets go: back to its own conversation.
    f.orchestrator.let_go(f.run.id, f.max.id).await.unwrap();
    assert!(f.claim_of(f.max.id).await.is_none());
    assert_eq!(
        f.host.moves.lock().await.last(),
        Some(&Move::Home(f.max.id))
    );
    let record = f.store.get_agent(&AgentKey::Id(f.max.id)).await.unwrap();
    assert_eq!(record.cwd, record.home());
}

#[tokio::test]
async fn a_lead_that_cannot_move_and_is_held_elsewhere_is_busy() {
    let f = Fixture::new().await;
    f.host
        .pinned
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let dir = f.orchestrator.integration_path(&f.run);
    f.orchestrator
        .claim(&f.max, f.run.id, None, ClaimRole::Lead, false)
        .await
        .unwrap();
    let err = f
        .orchestrator
        .lead_in(&f.max, RunId::new(), &dir)
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Busy(_)), "{err:?}");
}
