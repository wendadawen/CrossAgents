use super::*;
use crossagents_core::{TaskId, TaskReport, TaskSpec};

fn task() -> Task {
    let now = Utc::now();
    Task {
        id: TaskId::new(),
        run_id: crossagents_core::RunId::new(),
        key: "a".into(),
        title: "t".into(),
        spec: TaskSpec::default(),
        depends_on: Vec::new(),
        issuer: None,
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
        status: TaskStatus::Running,
        attempts: 1,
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
    }
}

#[test]
fn platform_faults_are_retried_and_agent_errors_are_not() {
    for error in [
        "request timed out after 600s",
        "the host is offline",
        "could not create the worktree directory",
        "connection reset by peer",
        "stream disconnected before completion",
    ] {
        let fault = classify(error);
        assert!(fault.allowance().is_some(), "{error}: {fault:?}");
    }
    for error in [
        "agent_error: invalid api key",
        "401 unauthorized",
        "your quota is exhausted",
        "model not found: gpt-9",
        "账户额度不足",
    ] {
        assert_eq!(classify(error), Fault::AgentError, "{error}");
    }
    // No retry without a reason to think it helps.
    assert_eq!(classify("the worker gave up"), Fault::Unknown);
}

#[test]
fn a_polluted_session_is_told_apart() {
    for error in [
        "context length exceeded: 200000 > 128000",
        "prompt is too long",
        "上下文溢出",
    ] {
        assert_eq!(classify(error), Fault::SessionLost, "{error}");
    }
}

#[test]
fn retries_stop_at_the_cap() {
    assert_eq!(action_for(Fault::Infrastructure, 0), Action::RetrySame);
    assert_eq!(action_for(Fault::Infrastructure, 1), Action::RetrySame);
    assert_eq!(action_for(Fault::Infrastructure, 2), Action::Stop);
    assert_eq!(action_for(Fault::SessionLost, 0), Action::RetryNewSession);
    assert_eq!(action_for(Fault::SessionLost, 2), Action::Stop);
    // The network gets one more try.
    assert_eq!(action_for(Fault::Network, 2), Action::RetrySame);
    assert_eq!(action_for(Fault::Network, 3), Action::Stop);
    assert_eq!(action_for(Fault::AgentError, 0), Action::Stop);
    assert_eq!(action_for(Fault::Unknown, 0), Action::Stop);
}

#[test]
fn runs_record_their_start_end_and_retry() {
    let mut t = task();
    let worker = AgentId::new();
    let message = MessageId::new();
    begin(&mut t, Some(worker), Some(message));
    assert_eq!(t.runs.len(), 1);
    assert_eq!(t.runs[0].index, 1);
    assert_eq!(t.runs[0].outcome, TaskRunOutcome::Running);
    assert!(t.runs[0].ended_at.is_none());
    assert_eq!(retries_so_far(&t), 0);

    assert!(close(
        &mut t,
        TaskRunOutcome::Infrastructure,
        Some("timed out".into()),
        true
    ));
    assert_eq!(t.runs[0].outcome, TaskRunOutcome::Infrastructure);
    assert!(t.runs[0].ended_at.is_some());
    assert!(t.runs[0].retried);
    // A closed run is not closed twice (a duplicate event changes nothing).
    assert!(!close(&mut t, TaskRunOutcome::NoReport, None, false));

    begin(&mut t, Some(worker), None);
    assert_eq!(t.runs.len(), 2);
    assert_eq!(t.runs[1].index, 2);
    // The retry before the last one counts.
    assert_eq!(retries_so_far(&t), 1);
}

#[test]
fn a_new_run_closes_one_left_open() {
    let mut t = task();
    begin(&mut t, Some(AgentId::new()), None);
    begin(&mut t, Some(AgentId::new()), None);
    assert_eq!(t.runs.len(), 2);
    assert_eq!(t.runs[0].outcome, TaskRunOutcome::NoReport);
    assert_eq!(t.runs[0].note.as_deref(), Some("a new run started"));
    assert_eq!(t.runs[1].outcome, TaskRunOutcome::Running);
}

#[test]
fn only_the_open_runs_turn_counts() {
    let mut t = task();
    let worker = AgentId::new();
    let turn = MessageId::new();
    begin(&mut t, Some(worker), Some(turn));
    assert!(open_run(&t, worker, Some(&turn)));
    // Another turn, or another agent, is not this run's.
    assert!(!open_run(&t, worker, Some(&MessageId::new())));
    assert!(!open_run(&t, AgentId::new(), Some(&turn)));
    // An event with no turn id (a process that died) is taken as this run's.
    assert!(open_run(&t, worker, None));
}

#[test]
fn a_task_with_no_runs_has_no_retries_and_closes_nothing() {
    let old = serde_json::json!({
        "id": TaskId::new(), "run_id": crossagents_core::RunId::new(),
        "key": "a", "title": "t", "spec": { "goal": "g" }, "status": "running",
        "attempts": 1, "created_at": Utc::now(), "updated_at": Utc::now(),
    });
    let task: Task = serde_json::from_value(old).unwrap();
    assert!(task.runs.is_empty());
    assert_eq!(retries_so_far(&task), 0);
    assert!(!close(
        &mut task.clone(),
        TaskRunOutcome::Reported,
        None,
        false
    ));
}

// -----------------------------------------------------------------------------------
// The whole way through: a dispatch, a turn that fails, and what the hub does about it.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use crossagents_core::{
    Agent, AgentStatus, CheckResult, CoreError, Envelope, EventBus, LandMode, MessageSource,
    RunConfig, RunPolicy, Store,
};
use crossagents_store_sqlite::SqliteStore;

use crate::engine::{Orchestrator, OrchestratorConfig};
use crate::host::AgentHost;
use crate::verify::Verifier;
use crate::workspace::{Synced, WorkspaceProvider};

/// Records what was sent where; clones are real agents in the store.
struct FakeHost {
    store: Arc<dyn Store>,
    sent: tokio::sync::Mutex<Vec<(AgentId, String)>>,
    notices: tokio::sync::Mutex<Vec<String>>,
    /// Whether a message waits for the agent (`has_queued`).
    queued: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl AgentHost for FakeHost {
    async fn has_queued(&self, _: AgentId) -> bool {
        self.queued.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn send(&self, _: AgentId, _: MessageSource, _: String) -> Result<(), CoreError> {
        Ok(())
    }
    async fn send_envelope(
        &self,
        to: AgentId,
        envelope: Envelope,
        _: bool,
    ) -> Result<(), CoreError> {
        self.sent.lock().await.push((to, envelope.text));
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
    async fn usage_report(
        &self,
        _: Option<crossagents_core::RunId>,
    ) -> Result<serde_json::Value, CoreError> {
        Ok(serde_json::json!({}))
    }
    async fn archive_agent(&self, _: AgentId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn stop_agent(&self, _: AgentId) -> Result<(), CoreError> {
        Ok(())
    }
    async fn place(&self, agent: AgentId, dir: &Path, _: bool) -> Result<(), CoreError> {
        self.store.update_agent_cwd(agent, dir).await
    }
    async fn send_home(&self, agent: AgentId) -> Result<bool, CoreError> {
        let record = self.store.get_agent(agent).await?;
        self.store.update_agent_cwd(agent, record.home()).await?;
        Ok(true)
    }
    async fn can_move(&self, _: &Agent) -> bool {
        true
    }
}

/// Every git operation succeeds and does nothing.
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
    async fn check(&self, _: &Path, _: &[String]) -> Vec<CheckResult> {
        Vec::new()
    }
}

struct Live {
    store: Arc<dyn Store>,
    orchestrator: Arc<Orchestrator>,
    host: Arc<FakeHost>,
    run: Run,
    lead: Agent,
    worker: Agent,
    _home: tempfile::TempDir,
}

async fn live() -> Live {
    let home = tempfile::tempdir().unwrap();
    let repo = home.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
    let host = Arc::new(FakeHost {
        store: store.clone(),
        sent: tokio::sync::Mutex::new(Vec::new()),
        notices: tokio::sync::Mutex::new(Vec::new()),
        queued: std::sync::atomic::AtomicBool::new(false),
    });
    let orchestrator = Orchestrator::new_with_providers(
        store.clone(),
        Arc::new(EventBus::new(store.clone())),
        host.clone(),
        Arc::new(NoopWorkspaces),
        Arc::new(NoChecks),
        OrchestratorConfig {
            worktrees: home.path().join("worktrees"),
            locks: home.path().join("locks"),
            tool_dirs: Vec::new(),
            build_cache_limit: u64::MAX,
        },
    );
    let lead = agent("Ada", &repo);
    let worker = agent("Rex", &repo);
    for a in [&lead, &worker] {
        store.insert_team_agent(a).await.unwrap();
    }
    let run = Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        id: crossagents_core::RunId::new(),
        title: "a run".into(),
        request: "build it".into(),
        planner: lead.id,
        status: crossagents_core::RunStatus::Running,
        config: RunConfig {
            worker: worker.id,
            reviewer: None,
            auto_approve: true,
            max_attempts: 3,
            team: vec![worker.id],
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
    store.insert_run(&run).await.unwrap();
    Live {
        store,
        orchestrator,
        host,
        run,
        lead,
        worker,
        _home: home,
    }
}

fn agent(name: &str, home: &Path) -> Agent {
    Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "mock".into(),
        driver: None,
        model: None,
        home: home.to_path_buf(),
        cwd: home.to_path_buf(),
        config: serde_json::json!({}),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: None,
    }
}

impl Live {
    async fn dispatched(&self, key: &str) -> Task {
        let task = task_in(&self.run, key);
        self.store.insert_task(&task).await.unwrap();
        let mut task = self.store.get_task(task.id).await.unwrap();
        self.orchestrator
            .dispatch(&self.run, &mut task)
            .await
            .unwrap();
        self.orchestrator.drain_relays().await;
        self.store.get_task(task.id).await.unwrap()
    }

    /// The turn of the run that is open now ends with `error`.
    async fn end_turn(&self, task: &mut Task, error: Option<&str>) -> Task {
        self.finish_turn(task, error, false).await
    }

    /// The turn of the run that is open now is cancelled (`agent_send` with `now: true`,
    /// or a stop).
    async fn cancel_turn(&self, task: &mut Task) -> Task {
        self.finish_turn(task, None, true).await
    }

    async fn finish_turn(&self, task: &mut Task, error: Option<&str>, cancelled: bool) -> Task {
        let turn = task.runs.last().and_then(|run| run.message);
        let agent = task.assignee.unwrap();
        self.orchestrator
            .turn_ended(
                &self.run,
                task,
                agent,
                turn,
                error.map(str::to_owned),
                cancelled,
            )
            .await;
        self.orchestrator.drain_relays().await;
        self.store.get_task(task.id).await.unwrap()
    }
}

fn task_in(run: &Run, key: &str) -> Task {
    let now = Utc::now();
    Task {
        id: TaskId::new(),
        run_id: run.id,
        key: key.into(),
        title: format!("task {key}"),
        spec: TaskSpec {
            goal: format!("do {key}"),
            ..TaskSpec::default()
        },
        depends_on: Vec::new(),
        issuer: Some(run.planner),
        assignee: None,
        reviewer: None,
        worker_template: Some(run.config.worker),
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
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn an_offline_fault_is_retried_in_the_same_session() {
    let f = live().await;
    let task = f.dispatched("a").await;
    assert_eq!(task.runs.len(), 1);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::Running);
    let first_turn = task.runs[0].message.expect("the opening was recorded");
    assert_eq!(f.host.sent.lock().await.len(), 1);

    let mut task = task;
    let same = task.assignee;
    let task = f
        .end_turn(&mut task, Some("the runtime host is offline"))
        .await;
    assert_eq!(task.status, TaskStatus::Running, "a retry, not a stall");
    assert_eq!(task.assignee, same, "same session");
    assert_eq!(task.runs.len(), 2);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::Infrastructure);
    assert!(task.runs[0].retried);
    assert_eq!(
        task.runs[0].note.as_deref(),
        Some("the runtime host is offline")
    );
    assert_eq!(task.runs[1].outcome, TaskRunOutcome::Running);
    assert_ne!(task.runs[1].message, Some(first_turn));
    let sent = f.host.sent.lock().await;
    assert_eq!(sent.len(), 2);
    assert!(sent[1].1.contains("retrying"), "{}", sent[1].1);
    assert_eq!(Some(sent[1].0), same);
}

#[tokio::test]
async fn agent_errors_stop_the_task_and_say_why() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let task = f
        .end_turn(&mut task, Some("agent_error: invalid api key"))
        .await;
    assert_eq!(task.status, TaskStatus::Stalled, "not retried");
    assert_eq!(task.runs.len(), 1);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::AgentError);
    assert!(!task.runs[0].retried);
    let notices = f.host.notices.lock().await;
    assert!(
        notices
            .iter()
            .any(|n| n.contains("not retried automatically")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_polluted_session_is_replaced_in_the_same_directory() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let worktree = task.worktree.clone();
    let task = f
        .end_turn(&mut task, Some("context length exceeded: 400000 > 200000"))
        .await;
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.runs.len(), 2);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::SessionLost);
    assert!(task.runs[0].retried);
    // The teammate itself goes on, in a new session: nobody is cloned for it.
    assert_eq!(task.assignee, Some(f.worker.id), "the teammate itself");
    assert!(task.worker_fresh && task.worker_session.is_none(), "a new session");
    assert_eq!(f.store.list_agents().await.unwrap().len(), 2, "no new agent");
    assert_eq!(task.worktree, worktree, "in the directory it had");
}

#[tokio::test]
async fn a_duplicate_end_of_turn_changes_nothing() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let turn = task.runs[0].message;
    let agent = task.assignee.unwrap();
    f.orchestrator
        .turn_ended(
            &f.run,
            &mut task,
            agent,
            turn,
            Some("request timed out".into()),
            false,
        )
        .await;
    f.orchestrator.drain_relays().await;
    // The same event again: no second retry.
    let mut stored = f.store.get_task(task.id).await.unwrap();
    f.orchestrator
        .turn_ended(
            &f.run,
            &mut stored,
            agent,
            turn,
            Some("request timed out".into()),
            false,
        )
        .await;
    f.orchestrator.drain_relays().await;
    assert_eq!(f.store.get_task(task.id).await.unwrap().runs.len(), 2);
}

#[tokio::test]
async fn retries_stop_and_the_task_stalls_when_the_allowance_is_used_up() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    // Two retries (the cap), then a third failure that stops it.
    for _ in 0..MAX_INFRA_RETRIES {
        task = f.end_turn(&mut task, Some("request timed out")).await;
        assert_eq!(task.status, TaskStatus::Running, "{:?}", task.runs);
    }
    let task = f.end_turn(&mut task, Some("request timed out")).await;
    assert_eq!(task.status, TaskStatus::Stalled);
    // The first run and one per retry; the failure that used the allowance up is the last.
    assert_eq!(task.runs.len(), 1 + MAX_INFRA_RETRIES as usize);
    assert!(task.runs[..task.runs.len() - 1].iter().all(|r| r.retried));
    assert!(!task.runs.last().unwrap().retried);
    let notices = f.host.notices.lock().await;
    assert!(
        notices.iter().any(|n| n.contains("allowance is used up")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_turn_that_ends_without_a_report_does_not_end_the_task() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    // The first empty-handed turn is reminded, the second stalls.
    let mut task = f.end_turn(&mut task, None).await;
    let task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Stalled);
    assert_eq!(task.runs.len(), 1);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::NoReport);
    let _ = f.lead.id;
}

#[tokio::test]
async fn the_first_turn_without_a_report_is_reminded_once() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let first_turn = task.runs[0].message;
    let before = f.host.notices.lock().await.len();
    let mut task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Running, "reminded, not stalled");
    assert_eq!(task.runs.len(), 1, "the same run");
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::Running);
    assert_eq!(task.runs[0].note.as_deref(), Some(REMINDED));
    assert_ne!(
        task.runs[0].message, first_turn,
        "it takes the reminder's turn"
    );
    {
        let sent = f.host.sent.lock().await;
        assert_eq!(sent.len(), 2);
        assert_eq!(Some(sent[1].0), task.assignee);
        assert!(
            sent[1].1.contains("task_complete")
                && sent[1].1.contains("task_progress")
                && sent[1].1.contains("cannot wake a turn"),
            "{}",
            sent[1].1
        );
        assert_eq!(
            f.host.notices.lock().await.len(),
            before,
            "the lead is not told"
        );
    }
    // The reminder's turn also ends empty-handed: now it stalls, and no second reminder.
    let task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Stalled);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::NoReport);
    assert_eq!(f.host.sent.lock().await.len(), 2);
    let notices = f.host.notices.lock().await;
    assert!(
        notices
            .iter()
            .any(|n| n.contains("ended a turn without reporting")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_turn_cut_short_by_a_waiting_message_does_not_stall() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    // `agent_send now: true`: the turn ends cancelled (no error) with the message queued.
    f.host
        .queued
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let before = f.host.notices.lock().await.len();
    let mut task = f.cancel_turn(&mut task).await;
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.runs.len(), 2);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::NoReport);
    assert_eq!(task.runs[0].note.as_deref(), Some(SUPERSEDED));
    assert!(!task.runs[0].retried);
    assert_eq!(task.runs[1].outcome, TaskRunOutcome::Running);
    assert_eq!(task.runs[1].agent, task.assignee);
    assert!(task.runs[1].message.is_none(), "it takes the next turn");
    assert_eq!(
        f.host.notices.lock().await.len(),
        before,
        "the lead is not told"
    );
    assert_eq!(f.host.sent.lock().await.len(), 1, "nothing is sent");
    // The next turn is the new run's: with nothing waiting, it is reminded as usual.
    f.host
        .queued
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.runs[1].note.as_deref(), Some(REMINDED));
}

#[tokio::test]
async fn a_turn_that_ends_by_itself_is_reminded_even_with_a_message_waiting() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    // Not cancelled: a waiting message does not make it an interruption.
    f.host
        .queued
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.runs.len(), 1, "the run is not closed");
    assert_eq!(task.runs[0].note.as_deref(), Some(REMINDED));
    // And the second empty end stalls, waiting message or not.
    let task = f.end_turn(&mut task, None).await;
    assert_eq!(task.status, TaskStatus::Stalled);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::NoReport);
}

#[tokio::test]
async fn a_cancelled_turn_with_nothing_waiting_stalls_as_before() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let task = f.cancel_turn(&mut task).await;
    assert_eq!(task.status, TaskStatus::Stalled, "no reminder for a cancel");
    assert_eq!(task.runs.len(), 1);
    assert_eq!(task.runs[0].outcome, TaskRunOutcome::NoReport);
    assert_eq!(f.host.sent.lock().await.len(), 1, "nothing is sent");
    let notices = f.host.notices.lock().await;
    assert!(
        notices
            .iter()
            .any(|n| n.contains("ended a turn without reporting")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_reviewer_without_a_verdict_is_reminded_once() {
    let f = live().await;
    let mut task = f.dispatched("a").await;
    let reviewer = f.lead.id;
    task.reviewer = Some(reviewer);
    task.report.review_attempt = 1;
    task.report.reviewed_sha = Some("abc".into());
    let issuer = f.run.planner;
    // The first empty turn: reminded, the lead does not hear of it.
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    f.orchestrator.drain_relays().await;
    {
        let sent = f.host.sent.lock().await;
        let last = sent.last().unwrap();
        assert_eq!(last.0, reviewer);
        assert!(
            last.1.contains("review_submit")
                && last.1.contains("cannot wake a turn")
                && last.1.contains("reviewed_sha: abc")
                && last.1.contains("review_attempt: 1"),
            "{}",
            last.1
        );
    }
    // The second: the lead is told (no second reminder).
    let sent = f.host.sent.lock().await.len();
    assert!(
        !f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    f.orchestrator.drain_relays().await;
    assert_eq!(f.host.sent.lock().await.len(), sent);
    // A new review round gets its own reminder.
    task.report.review_attempt = 2;
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    // A cancelled turn: quiet only when a message waits for the reviewer.
    assert!(
        !f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, true)
            .await
    );
    f.host
        .queued
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, true)
            .await
    );
}
