use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Agent, AgentClaim, AgentId, AgentStatus, ClaimRole, CoreError, Envelope, EventBus, LandMode,
    MessageId, MessageSource, Run, RunConfig, RunId, RunPolicy, RunStatus, Store, Task,
    TaskId, TaskReport, TaskSpec, TaskStatus,
};
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::engine::{Orchestrator, OrchestratorConfig};
use crate::host::AgentHost;
use crate::verify::Verifier;
use crate::workspace::{Synced, WorkspaceProvider};

// ---------------------------------------------------------------------------------------
// Doubles

/// Answers messages, notices and moves; fails the move or the archive when told to.
#[derive(Default)]
pub(super) struct FakeHost {
    pub(super) will_not_go_home: AtomicBool,
    pub(super) will_not_archive: AtomicBool,
    pub(super) fail_stop: AtomicBool,
    pub(super) hang_stop: AtomicBool,
    pub(super) stop_calls: AtomicUsize,
    pub(super) busy: AtomicBool,
    pub(super) notices: Mutex<Vec<String>>,
    pub(super) delivered: Mutex<Vec<(AgentId, String)>>,
    /// Kept for the agent's next message, by topic; a newer one on a topic replaces it.
    /// Agents whose session was ended so that their next message opens a new one.
    pub(super) renewed: Mutex<Vec<AgentId>>,
}

impl FakeHost {
    pub(super) async fn delivered_to(&self, agent: AgentId) -> Vec<String> {
        self.delivered
            .lock()
            .await
            .iter()
            .filter(|(to, _)| *to == agent)
            .map(|(_, text)| text.clone())
            .collect()
    }

    /// Waits until a notice containing `what` was given to anyone.
    pub(super) async fn wait_for_notice(&self, what: &str) {
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            while !self.notices.lock().await.iter().any(|n| n.contains(what)) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no notice said {what:?}"));
    }
}

#[async_trait]
impl AgentHost for FakeHost {

    async fn send(&self, agent: AgentId, _: MessageSource, text: String) -> Result<(), CoreError> {
        self.delivered.lock().await.push((agent, text));
        Ok(())
    }
    async fn send_envelope(
        &self,
        agent: AgentId,
        envelope: Envelope,
        _: bool,
    ) -> Result<(), CoreError> {
        self.delivered.lock().await.push((agent, envelope.text));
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
        topic: &str,
        line: &str,
        _: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError> {
        self.notices.lock().await.push(format!("{topic}: {line}"));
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
        if self.will_not_archive.load(Ordering::SeqCst) {
            return Err(CoreError::Storage("the session cannot be stopped".into()));
        }
        Ok(())
    }
    async fn stop_agent(&self, _: AgentId) -> Result<(), CoreError> {
        self.stop_calls.fetch_add(1, Ordering::SeqCst);
        if self.hang_stop.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
        if self.fail_stop.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("driver stop failed".into()));
        }
        Ok(())
    }
    async fn send_home(&self, _: AgentId) -> Result<bool, CoreError> {
        if self.will_not_go_home.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("its turn will not end".into()));
        }
        Ok(true)
    }
    async fn is_busy(&self, _: AgentId) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
    async fn renew_session(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.renewed.lock().await.push(agent);
        Ok(true)
    }
}

/// Records what it was asked to do; fails the commit when told to.
#[derive(Default)]
pub(super) struct FakeWorkspaces {
    pub(super) cannot_commit: AtomicBool,
    pub(super) head: Mutex<Option<String>>,
    /// What `uncommitted` reports: work left in the checkout, not committed.
    pub(super) dirty: Mutex<Vec<String>>,
    pub(super) merged: Mutex<Vec<String>>,
    pub(super) removed: Mutex<Vec<PathBuf>>,
    /// What `changed_files` reports: the files the task's checkout changed.
    pub(super) changed: Mutex<Vec<String>>,
}

impl FakeWorkspaces {
    pub(super) async fn removed(&self) -> Vec<PathBuf> {
        self.removed.lock().await.clone()
    }

    pub(super) async fn merged(&self) -> Vec<String> {
        self.merged.lock().await.clone()
    }
}

#[async_trait]
impl WorkspaceProvider for FakeWorkspaces {
    async fn versioned(&self, _: &Path) -> bool {
        true
    }
    async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
        Ok("crossagents/run".into())
    }
    async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
        Ok(())
    }
    async fn commit_all(&self, _: &Path, _: &str) -> Result<bool, CoreError> {
        if self.cannot_commit.load(Ordering::SeqCst) {
            return Err(CoreError::Storage("index.lock is held".into()));
        }
        // Something to commit when the checkout has it; the head is what the test sets.
        let mut dirty = self.dirty.lock().await;
        let changed = !dirty.is_empty();
        dirty.clear();
        Ok(changed)
    }
    async fn diff_stat(&self, _: &Path, _: &str) -> Result<String, CoreError> {
        Ok(" a.txt | 1 +\n".into())
    }
    async fn diff(&self, _: &Path, _: &str, _: &[String]) -> Result<String, CoreError> {
        Ok(String::new())
    }
    async fn branch_diff(&self, _: &Path, _: &str, _: &str) -> Result<String, CoreError> {
        Ok(self.changed.lock().await.join("\n"))
    }
    async fn branch_head(&self, path: &Path, _: &str) -> Result<String, CoreError> {
        self.head(path).await
    }
    async fn merge(&self, _: &Path, branch: &str, _: &str) -> Result<(), CoreError> {
        self.merged.lock().await.push(branch.to_owned());
        Ok(())
    }
    async fn contains_commit(&self, _: &Path, _: &str, sha: &str) -> Result<bool, CoreError> {
        Ok(self.merged.lock().await.iter().any(|merged| merged == sha))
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
    async fn remove(&self, _: &Path, path: &Path, _: Option<&str>) -> Result<(), CoreError> {
        self.removed.lock().await.push(path.to_path_buf());
        Ok(())
    }
    async fn delete_branch(&self, _: &Path, _: &str) -> Result<(), CoreError> {
        Ok(())
    }
    async fn uncommitted(&self, _: &Path) -> Result<Vec<String>, CoreError> {
        Ok(self.dirty.lock().await.clone())
    }
    async fn changed_files(&self, _: &Path, _: &str) -> Result<Vec<String>, CoreError> {
        Ok(self.changed.lock().await.clone())
    }
    async fn head(&self, _: &Path) -> Result<String, CoreError> {
        Ok(self
            .head
            .lock()
            .await
            .clone()
            .unwrap_or_else(|| "fake-head".into()))
    }
}

/// Answers every check the way the test says, and counts the rounds it ran.
#[derive(Default)]
pub(super) struct FixedChecks {
    pub(super) answers: Vec<bool>,
    pub(super) rounds: Mutex<u32>,
    /// The command groups each round ran, in order.
    pub(super) seen: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl Verifier for FixedChecks {
    async fn check(&self, _: &Path, commands: &[String]) -> Vec<crossagents_core::CheckResult> {
        {
            let mut rounds = self.rounds.lock().await;
            *rounds += 1;
        }
        self.seen.lock().await.push(commands.to_vec());
        commands
            .iter()
            .enumerate()
            .map(|(i, command)| {
                crate::verify::test_check(
                    command.clone(),
                    if self.answers.get(i).copied().unwrap_or(true) {
                        0
                    } else {
                        1
                    },
                    String::new(),
                )
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------------------
// A run with one task in it

pub(super) struct Fixture {
    pub(super) store: Arc<dyn Store>,
    pub(super) orchestrator: Arc<Orchestrator>,
    pub(super) host: Arc<FakeHost>,
    pub(super) ws: Arc<FakeWorkspaces>,
    pub(super) checks: Arc<FixedChecks>,
    pub(super) worktrees: PathBuf,
    pub(super) run: Run,
    pub(super) task: Task,
    pub(super) lead: Agent,
    pub(super) worker: Agent,
    pub(super) _home: tempfile::TempDir,
}

impl Fixture {
    pub(super) async fn new(acceptance: &[&str]) -> Self {
        Fixture::with_checks(acceptance, Vec::new()).await
    }

    pub(super) async fn with_checks(acceptance: &[&str], checks: Vec<bool>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let worktrees = home.path().join("worktrees");
        let repo = home.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let host = Arc::new(FakeHost::default());
        let ws = Arc::new(FakeWorkspaces::default());
        let checks = Arc::new(FixedChecks {
            answers: checks,
            rounds: Mutex::new(0),
            seen: Mutex::new(Vec::new()),
        });
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            host.clone(),
            ws.clone(),
            checks.clone(),
            OrchestratorConfig {
                worktrees: worktrees.clone(),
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
            work_id: Some(crossagents_core::WorkId::new()),
            continuation: None,
            id: RunId::new(),
            title: "a run".into(),
            request: "build it".into(),
            planner: lead.id,
            status: RunStatus::Running,
            config: RunConfig {
                worker: worker.id,
                reviewer: None,
                auto_approve: true,
                max_attempts: 3,
                team: vec![worker.id],
                policy: RunPolicy::default(),
            },
            repo: repo.clone(),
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
        let worktree = worktrees.join(short(&run.id)).join("a");
        std::fs::create_dir_all(&worktree).unwrap();
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: "a".into(),
            title: "task a".into(),
            spec: TaskSpec {
                goal: "do a".into(),
                acceptance: acceptance.iter().map(|c| (*c).to_owned()).collect(),
                ..TaskSpec::default()
            },
            depends_on: Vec::new(),
            issuer: Some(lead.id),
            assignee: Some(worker.id),
            reviewer: None,
            worker_template: Some(worker.id),
            reviewer_template: None,
            worker_fresh: false,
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
            branch: Some("crossagents/run-a".into()),
            worktree: Some(worktree),
            report: TaskReport::default(),
            parent: None,
            progress: None,
            handoffs: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store.insert_task(&task).await.unwrap();
        // The worker works on it (fresh: false: the agent itself, so letting go sends it home).
        store
            .claim_agent(&AgentClaim::new(
                worker.id,
                run.id,
                Some(task.id),
                ClaimRole::Worker,
                false,
            ))
            .await
            .unwrap();
        // And the lead leading it, as a copy (archived when let go of).
        store
            .claim_agent(&AgentClaim::new(
                lead.id,
                run.id,
                None,
                ClaimRole::Lead,
                true,
            ))
            .await
            .unwrap();
        Self {
            store,
            orchestrator,
            host,
            ws,
            checks,
            worktrees,
            run,
            task,
            lead,
            worker,
            _home: home,
        }
    }

    pub(super) async fn task(&self) -> Task {
        self.store.get_task(self.task.id).await.unwrap()
    }

    /// Install the durable placement of a synthetic review for tests of verdict handling.
    pub(super) async fn fake_review(
        &self,
        reviewer: &Agent,
        round: u32,
        commit: &str,
        present: bool,
    ) {
        let mut task = self.task().await;
        task.status = TaskStatus::Reviewing;
        task.reviewer = Some(reviewer.id);
        task.report.verified_sha = Some(commit.into());
        task.report.reviewed_sha = Some(commit.into());
        task.report.review_attempt = round;
        let review = crate::workspace::ReviewWorkspace::new(
            &self.worktrees.join(short(&self.run.id)),
            &task,
            round,
            commit.into(),
        );
        task.report.review_workspace = Some(review.path.clone());
        task.record_verification_receipt(commit.into(), task.spec.acceptance.clone(), None);
        self.store.update_task(&task).await.unwrap();
        if present {
            self.store.insert_team_agent(reviewer).await.unwrap();
            let mut work = self
                .store
                .get_work(self.run.work_id.unwrap())
                .await
                .unwrap();
            work.team.push(reviewer.id);
            self.store.update_work(&work).await.unwrap();
            self.store
                .update_agent_cwd(reviewer.id, &review.path)
                .await
                .unwrap();
            self.store
                .claim_agent(&AgentClaim::new(
                    reviewer.id,
                    self.run.id,
                    Some(task.id),
                    ClaimRole::Reviewer,
                    false,
                ))
                .await
                .unwrap();
        }
    }

    pub(super) async fn run(&self) -> Run {
        self.store.get_run(self.run.id).await.unwrap()
    }

    /// Waits for the background verification to settle the task.
    pub(super) async fn settled(&self) -> Task {
        for _ in 0..200 {
            let task = self.task().await;
            if task.status != TaskStatus::Verifying {
                return task;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the task is still verifying: {:?}", self.task().await);
    }
}

pub(super) fn agent(name: &str, home: &Path) -> Agent {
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

/// The `short` id a run's directory is named by (eight hex digits of the id).
pub(super) fn short(id: &RunId) -> String {
    let s = id.to_string().replace('-', "");
    s[s.len() - 8..].to_owned()
}

