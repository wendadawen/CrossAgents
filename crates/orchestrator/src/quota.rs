//! Quota-aware seating: a task's worker is the teammate it is for,
//! on an account that has quota left; when no account of that vendor has, another teammate
//! of the team takes it (with a handoff card); when none can, the task waits and says why.
//! A worker that hits its limit mid-task hands the task over the same way. Each move is
//! said in the run. Nothing is cloned: the teammate itself does the work, in a segment of
//! its own life on the task.

use crossagents_core::model::{Route, RouteMode};
use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, EventKind, HandoffKind, Run, RunStatus, SegmentPlan,
    SegmentSession, Task, TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;

pub(crate) struct RouteSeat {
    pub(crate) template: AgentId,
    pub(crate) role: ClaimRole,
    pub(crate) session: SegmentSession,
    pub(crate) restore: bool,
    pub(crate) limited: Option<AgentId>,
}

impl Orchestrator {
    /// Seats the teammate that works on `task` (as `role`): `template`, the teammate the task
    /// is for, on an account with quota left; else another teammate of the team (`Teammate`);
    /// else it is an error that says why, and the task waits. `session` is how it takes the
    /// task: a new CLI session (the account may then be another login of the same vendor) or
    /// its own conversation (which lives on its own account, so only that one will do).
    /// Returns the teammate seated, the one the task was for, and why it did not go as
    /// planned (said in `task.progress`).
    pub(crate) async fn routed_worker(
        &self,
        run: &Run,
        task: &mut Task,
        seat_spec: RouteSeat,
    ) -> Result<(Agent, AgentId, Option<String>), CoreError> {
        let RouteSeat {
            template,
            role,
            session,
            restore,
            limited,
        } = seat_spec;
        let team = self.quota_members(run, template).await?;
        if limited.is_none() && !team.contains(&template) {
            let requested = self.store.get_agent(template).await?;
            self.require_teammate(run, &requested).await?;
        }
        let keeps = session == SegmentSession::Keep;
        // Its own conversation keeps the vendor's prompt cache on its account, so it moves
        // only when there is hardly any quota left; a new session
        // starts wherever there is room.
        let mode = if keeps {
            RouteMode::Rework
        } else {
            RouteMode::Fresh
        };
        let decision = self.host.route(template, &team, limited, mode).await;
        let (member, account, reason) = match decision.route.clone() {
            Route::Same => (template, None, None),
            // The conversation of `Keep` lives on its own account: it takes the task as it
            // is, and `take_self` refuses when that account cannot take it.
            Route::Account { reason, .. } | Route::Teammate { reason, .. } if keeps => {
                (template, None, Some(reason))
            }
            Route::Exhausted { reason } if keeps => (template, None, Some(reason)),
            Route::Account { account, reason } => (template, Some(account), Some(reason)),
            Route::Teammate { agent, reason } => (agent, None, Some(reason)),
            Route::Exhausted { reason } => {
                return Err(CoreError::Conflict(format!(
                    "{reason}: the task waits for an account with quota"
                )));
            }
        };
        let seat = self.store.get_agent(member).await?;
        // What the person picked for this task fits the teammate it was for, not another.
        let own = member == template && role == ClaimRole::Worker;
        let plan = SegmentPlan {
            session,
            model: task.model.clone().filter(|_| own),
            effort: task.effort.clone().filter(|_| own),
            account,
        };
        self.take_self(run, task, &seat, role, restore, &plan)
            .await?;
        if role == ClaimRole::Worker && member != template {
            // The scheduler counts the teammate who has the task as occupied.
            task.worker_template = Some(member);
        }
        // How this dispatch chose its account, for `run trace`.
        self.publish(EventKind::TaskRouted {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            account: decision.chosen.clone(),
            candidates: decision.candidates.clone(),
        })
        .await;
        // Quota that resets soon with much of it unused is worth more work now (§2.5).
        for tip in &decision.expiring {
            self.notice(
                run.planner,
                &format!("quota:expiring:{}", tip.account),
                &tip.line(),
                crossagents_core::NoticeClass::Batch,
            )
            .await;
        }
        if let Some(reason) = &reason {
            // Stored before it is announced: whoever reads the task on the event sees why.
            task.progress = Some(reason.clone());
            task.updated_at = chrono::Utc::now();
            self.store.update_task(task).await?;
            self.publish(EventKind::TaskRerouted {
                run_id: run.id,
                id: task.id,
                key: task.key.clone(),
                to: seat.id,
                reason: reason.clone(),
            })
            .await;
            let line = if member == template {
                format!("{}: {reason}; {} 换了个账号", brief::task_ref(task), seat.name)
            } else {
                let from = self.name_of(template).await.unwrap_or_default();
                format!(
                    "{}: {reason}; 原定 {from}，改交给 {}",
                    brief::task_ref(task),
                    seat.name
                )
            };
            self.notice(
                run.planner,
                &format!("task:{}:route", task.id),
                &line,
                crossagents_core::NoticeClass::Silent,
            )
            .await;
        }
        Ok((seat, template, reason))
    }

    /// `agent` hit its account's limit. If it works on a task, the task goes to a worker on
    /// an account (or a teammate) with quota left, in the same worktree.
    pub(crate) async fn rate_limited(&self, agent: AgentId, why: &str) -> Result<(), CoreError> {
        let Some((run, task)) = self.task_for_agent(agent).await else {
            return Ok(());
        };
        if task.assignee != Some(agent) || run.status != RunStatus::Running {
            return Ok(());
        }
        let guard = self.lock(run.id).await;
        let run = self.store.get_run(run.id).await?;
        if run.status != RunStatus::Running {
            return Ok(());
        }
        let task = self.store.get_task(task.id).await?;
        if task.assignee != Some(agent)
            || !matches!(task.status, TaskStatus::Running | TaskStatus::Stalled)
        {
            return Ok(());
        }
        let template = task.worker_template.unwrap_or(run.config.worker);
        let team = self.quota_members(&run, template).await?;
        let decision = self
            .host
            .route(template, &team, Some(agent), route_mode(&task))
            .await;
        let has_new_seat = match decision.route {
            Route::Account { .. } => team.contains(&template),
            Route::Teammate { agent, .. } => team.contains(&agent),
            Route::Same | Route::Exhausted { .. } => false,
        };
        if !has_new_seat {
            self.notice(
                run.planner,
                &format!("task:{}:route", task.id),
                &format!(
                    "{}: its worker hit its quota ({why}) and no other account or teammate on the current team has quota left.",
                    brief::task_ref(&task)
                ),
                crossagents_core::NoticeClass::Decide,
            )
            .await;
            return Ok(());
        }
        let _ = self.host.interrupt(agent).await;
        drop(guard);
        // The teammate itself goes on, in a new session on the account with quota (or
        // another teammate takes over): its turn has to be over before it moves.
        self.wait_idle(agent).await;
        let _guard = self.lock(run.id).await;
        let run = self.store.get_run(run.id).await?;
        if run.status != RunStatus::Running {
            return Ok(());
        }
        let mut task = self.store.get_task(task.id).await?;
        if task.assignee != Some(agent)
            || !matches!(task.status, TaskStatus::Running | TaskStatus::Stalled)
        {
            return Ok(());
        }
        let template = task.worker_template.unwrap_or(run.config.worker);
        let left = self.left_by_worker(&run, &task, Some(agent)).await;
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            Some(agent),
            crossagents_core::HandoffOutcome::Reassigned,
        );
        // The run lets go of it: it goes home.
        self.let_go_task(run.id, task.id, Some(ClaimRole::Worker))
            .await;
        let (worker, cloned, rerouted) = match self
            .routed_worker(
                &run,
                &mut task,
                RouteSeat {
                    template,
                    role: ClaimRole::Worker,
                    session: SegmentSession::New,
                    restore: false,
                    limited: Some(agent),
                },
            )
            .await
        {
            Ok(seated) => seated,
            Err(err) => {
                // Nobody has it now: its issuer decides, with the reason.
                task.assignee = None;
                if task.status == TaskStatus::Running {
                    self.transition(&mut task, TaskStatus::Stalled).await?;
                }
                self.notice(
                    task.issuer_or(run.planner),
                    &format!("task:{}:route", task.id),
                    &format!(
                        "{}: its worker hit its quota ({why}) and the task could not be handed on: {err}. task_assign it to someone else.",
                        brief::task_ref(&task)
                    ),
                    crossagents_core::NoticeClass::Decide,
                )
                .await;
                return Ok(());
            }
        };
        task.assignee = Some(worker.id);
        task.worker_session = None;
        if task.status != TaskStatus::Running {
            self.transition(&mut task, TaskStatus::Running).await?;
        } else {
            task.updated_at = chrono::Utc::now();
            self.store.update_task(&task).await?;
        }
        let reason = rerouted.unwrap_or_else(|| format!("its worker hit its quota ({why})"));
        let template_name = self.name_of(cloned).await;
        let card = self
            .hand_off(
                &run,
                &mut task,
                crate::handoff::HandoffSpec {
                    kind: HandoffKind::Reroute,
                    left,
                    worker: &worker,
                    template: template_name,
                    reason: Some(reason),
                },
            )
            .await?;
        let issuer = task.issuer_or(run.planner);
        self.notify_dispatched(issuer, &task, &card).await;
        let machine = crate::machine::current_async().await;
        let opening = brief::handover_with(&task, &card, &machine);
        self.relay(worker.id, issuer, opening, None);
        Ok(())
    }
}

impl Orchestrator {
    /// Waits until `agent` has no turn running and nothing queued, for a little while: a
    /// teammate that was interrupted ends its turn first, and only then can it move.
    pub(crate) async fn wait_idle(&self, agent: AgentId) {
        let deadline = tokio::time::Instant::now() + self.round_wait_limit();
        while self.host.is_busy(agent).await && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

/// A task that came back for rework keeps its worker's conversation (and prompt cache), so
/// routing holds on to its account longer.
fn route_mode(task: &Task) -> RouteMode {
    if task.attempts > 1 || !task.report.rework.is_empty() {
        RouteMode::Rework
    } else {
        RouteMode::Fresh
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use crossagents_core::model::{Route, RouteDecision, RouteMode};
    use crossagents_core::{
        Agent, AgentId, AgentStatus, CoreError, Envelope, EventBus, LandMode, MessageId,
        MessageSource, Run, RunConfig, RunId, RunMode, RunPolicy, RunStatus, Store, Task, TaskId,
        TaskReport, TaskSpec, TaskStatus,
    };
    use crossagents_store_sqlite::SqliteStore;
    use serde_json::{Value, json};
    use tokio::sync::Notify;

    use crate::engine::{Orchestrator, OrchestratorConfig};
    use crate::host::AgentHost;
    use crate::verify::Verifier;
    use crate::workspace::{Synced, WorkspaceProvider};

    struct SlowInterruptHost {
        busy: AtomicBool,
        interrupted: Notify,
        backup: AgentId,
    }

    #[async_trait]
    impl AgentHost for SlowInterruptHost {
        async fn send(&self, _: AgentId, _: MessageSource, _: String) -> Result<(), CoreError> {
            Ok(())
        }
        async fn send_envelope(&self, _: AgentId, _: Envelope, _: bool) -> Result<(), CoreError> {
            Ok(())
        }
        async fn interrupt(&self, _: AgentId) -> Result<(), CoreError> {
            self.interrupted.notify_one();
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
        async fn route(
            &self,
            _: AgentId,
            _: &[AgentId],
            _: Option<AgentId>,
            _: RouteMode,
        ) -> RouteDecision {
            RouteDecision {
                route: Route::Teammate {
                    agent: self.backup,
                    reason: "quota".into(),
                },
                ..RouteDecision::default()
            }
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
            self.busy.load(Ordering::SeqCst)
        }
        async fn can_move(&self, _: &Agent) -> bool {
            true
        }
    }

    struct StubWs;
    #[async_trait]
    impl WorkspaceProvider for StubWs {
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
            _: &Path,
            _: &str,
            _: &str,
            _: LandMode,
            _: &str,
        ) -> Result<String, CoreError> {
            Ok(String::new())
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
    }

    struct StubChecks;
    #[async_trait]
    impl Verifier for StubChecks {
        async fn check(&self, _: &Path, _: &[String]) -> Vec<crossagents_core::CheckResult> {
            Vec::new()
        }
    }

    fn make_agent(name: &str, repo: &Path) -> Agent {
        Agent {
            id: AgentId::new(),
            name: name.into(),
            name_source: Default::default(),
            plugin: "mock".into(),
            driver: None,
            model: None,
            home: repo.to_path_buf(),
            cwd: repo.to_path_buf(),
            config: json!({}),
            status: AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            topic: None,
            archived_at: None,
        }
    }

    #[tokio::test]
    async fn concurrent_rate_limited_and_cancel_do_not_deadlock_or_revive_run() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let lead = make_agent("Ada", &repo);
        let worker = make_agent("Rex", &repo);
        let backup = make_agent("Max", &repo);
        for a in [&lead, &worker, &backup] {
            store.insert_team_agent(a).await.unwrap();
        }
        let host = Arc::new(SlowInterruptHost {
            busy: AtomicBool::new(true),
            interrupted: Notify::new(),
            backup: backup.id,
        });
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            host.clone(),
            Arc::new(StubWs),
            Arc::new(StubChecks),
            OrchestratorConfig {
                worktrees: dir.path().join("worktrees"),
                locks: dir.path().join("locks"),
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        let now = Utc::now();
        let run = Run {
            origin_chat_id: None,
            work_id: None,
            continuation: None,
            id: RunId::new(),
            title: "quota race".into(),
            request: "build".into(),
            planner: lead.id,
            status: RunStatus::Running,
            config: RunConfig {
                worker: worker.id,
                reviewer: None,
                auto_approve: true,
                max_attempts: 2,
                team: vec![worker.id, backup.id],
                policy: RunPolicy::default(),
            },
            repo: repo.clone(),
            base_branch: "main".into(),
            branch: "crossagents/quota".into(),
            mode: RunMode::worktree(),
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
            created_at: now,
            updated_at: now,
        };
        store.insert_run(&run).await.unwrap();
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: "a".into(),
            title: "a".into(),
            spec: TaskSpec::default(),
            depends_on: Vec::new(),
            issuer: Some(lead.id),
            assignee: Some(worker.id),
            reviewer: None,
            worker_template: Some(worker.id),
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
            branch: Some("crossagents/task-a".into()),
            worktree: Some(dir.path().join("worktrees").join("wt")),
            report: TaskReport::default(),
            parent: None,
            progress: None,
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        store.insert_task(&task).await.unwrap();

        let orch = orchestrator.clone();
        let worker_id = worker.id;
        let rl = tokio::spawn(async move { orch.rate_limited(worker_id, "429").await });

        tokio::time::timeout(Duration::from_secs(2), host.interrupted.notified())
            .await
            .expect("rate_limited should interrupt worker");
        // Wait briefly so rate_limited releases the run lock and enters wait_idle.
        tokio::time::sleep(Duration::from_millis(20)).await;

        let cancelled = tokio::time::timeout(Duration::from_secs(2), orchestrator.cancel(run.id))
            .await
            .expect("cancel must not block while rate_limited waits for idle")
            .unwrap();
        assert_eq!(cancelled.status, RunStatus::Cancelled);

        host.busy.store(false, Ordering::SeqCst);
        rl.await.unwrap().unwrap();

        assert_eq!(store.get_run(run.id).await.unwrap().status, RunStatus::Cancelled);
        let stored_task = store.get_task(task.id).await.unwrap();
        assert_eq!(stored_task.status, TaskStatus::Cancelled);
        assert!(stored_task.assignee.is_none());
    }
}
