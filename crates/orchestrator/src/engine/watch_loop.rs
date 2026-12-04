//! Run completion, lead commits, task failure notices, event-bus watcher, and hub-restart recovery.

use std::sync::Arc;

use crossagents_core::{
    AgentId, AgentStatus, CoreError, EventKind, MessageId, NoticeClass, Run, RunStatus, RunVerification,
    StopReason, Task, TaskId, TaskRunOutcome, TaskStatus,
};

use crate::brief;

use super::{Orchestrator, lock_unpoisoned};

impl Orchestrator {
    /// Closing a round records delivery independently of task cancellations and verification.
    /// A failed task or check makes the round fail even when some work was delivered.
    /// If all tasks were cancelled and nothing was delivered, the round was abandoned.
    pub(crate) async fn finish_run(
        &self,
        run: &mut Run,
        tasks: &[Task],
        changed: bool,
    ) -> Result<(), CoreError> {
        let failed = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Failed)
            .count();
        let cancelled = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Cancelled)
            .count();
        let checks_failed = run.delivery.as_ref().is_some_and(|delivery| delivery.verification == RunVerification::Failed);
        let status = if failed > 0 || checks_failed {
            RunStatus::Failed
        } else if !changed && cancelled > 0 && cancelled == tasks.len() {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let mut reasons = Vec::new();
        if failed > 0 {
            reasons.push(format!("{failed} of {} tasks failed", tasks.len()));
        }
        if cancelled > 0 {
            reasons.push(format!("{cancelled} of {} tasks cancelled", tasks.len()));
        }
        if checks_failed {
            reasons.push("the project's checks failed".into());
        }
        let note = (!reasons.is_empty()).then(|| reasons.join(", "));
        // Ending scheduling does not end the conversation or discard its workspace.
        // Release occupancy without moving or archiving the lead. Explicit cleanup owns
        // those operations; a future run_next can claim this session and reuse its tree.
        for claim in self.store.list_claims(Some(run.id)).await? {
            self.store.release_agent(claim.agent_id, run.id).await?;
        }
        self.set_run_status(run, status, note).await?;
        self.evict_run_maps(run, tasks, false).await;
        Ok(())
    }

    /// Commits what the lead left uncommitted in the run's checkout, so that branching off
    /// the run branch, merging into it and landing it see the lead's work. `false` when there
    /// was nothing (or no checkout) — and never in the person's own directory, which the hub
    /// neither commits nor stages.
    pub(crate) async fn commit_lead(&self, run: &Run, message: &str) -> Result<bool, CoreError> {
        let dir = self.integration_path(run);
        if !run.works_in_checkout()
            || !dir.exists()
            || (run.work_id.is_some() && self.workspaces.current_branch(&dir).await? != run.branch)
        {
            return Ok(false);
        }
        self.ws_for(run).commit_all(&dir, message).await
    }

    /// Whether the actual run content differs from its landing target. Task outcomes are
    /// independent: a later commit may revert every accepted task.
    pub(crate) async fn has_changes(&self, run: &Run) -> Result<bool, CoreError> {
        if !run.versioned() {
            return Ok(false);
        }
        let ws = self.ws_for(run);
        let base = self.round_base(run).await?.0;
        if run.leads_in_place() {
            let dir = self.inplace_checks_dir(run).await.unwrap_or_else(|| self.integration_path(run));
            return Ok(!ws.changed_files(&dir, &base).await?.is_empty());
        }
        let dir = self.integration_path(run);
        if dir.exists() && ws.current_branch(&dir).await? == run.branch {
            return Ok(!ws.changed_files(&dir, &base).await?.is_empty());
        }
        Ok(!ws.branch_diff(&run.repo, &base, &run.branch).await?.trim().is_empty())
    }

    // -----------------------------------------------------------------------------------
    // Task outcomes

    /// The task cannot go on (e.g. its worker could not start). Its issuer hears about it.
    pub(crate) async fn fail_task(
        &self,
        run: &mut Run,
        task: &mut Task,
        reason: String,
    ) -> Result<(), CoreError> {
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            task.assignee,
            crossagents_core::HandoffOutcome::Failed,
        );
        let released = self
            .release_agents_for(task, Some(TaskStatus::Failed))
            .await;
        // Keep the branch so the issuer or a person can inspect what was done.
        self.cleanup_worktree(run, task, false, released.is_empty())
            .await;
        task.report.failure = Some(reason.clone());
        self.transition(task, TaskStatus::Failed).await?;
        self.notice(
            task.issuer_or(run.planner),
            &format!("task:{}", task.id),
            &format!("Task {} failed: {reason}", brief::task_ref(task)),
            NoticeClass::Decide,
        )
        .await;
        Box::pin(self.schedule(run)).await
    }

    /// A line in an agent's notification digest. `class` decides whether it wakes them.
    pub(crate) async fn notice(&self, agent: AgentId, topic: &str, line: &str, class: NoticeClass) {
        if let Err(err) = self.host.notify(agent, topic, line, class).await {
            tracing::warn!(%agent, error = %err, "cannot deliver a notice");
        }
    }

    // -----------------------------------------------------------------------------------
    // Reacting to agents

    /// Follows agent events to notice assignees and reviewers that stop without reporting.
    /// Follows the commands agents run (`crate::running`, for display), handing the event on.
    fn note_running(&self, event: crossagents_core::Event) -> EventKind {
        crate::engine::lock_unpoisoned(&self.running).push(&event);
        event.kind
    }

    /// Starts the orchestrator's event-bus watcher, prunes unused build caches, triggers
    /// background worktree/in-place recovery, drops stale claims, and resumes open runs.
    pub async fn start(self: &Arc<Self>) -> Result<(), CoreError> {
        self.reconcile_approvals().await?;
        self.watch();
        self.prune_build_cache();
        {
            let orchestrator = self.clone();
            tokio::spawn(async move {
                orchestrator.sweep_worktrees().await;
                orchestrator.recover_inplace_applies().await;
            });
        }
        if let Err(err) = self.settle_claims().await {
            tracing::warn!(error = %err, "cannot drop stale claims");
        }
        self.resume().await
    }

    /// Expires waiting watch rules and timed-out open questions on the hub clock tick.
    pub async fn expire_due(&self) {
        if let Err(err) = self.expire_watches().await {
            tracing::warn!(error = %err, "cannot expire watches");
        }
        if let Err(err) = self.expire_questions().await {
            tracing::warn!(error = %err, "cannot time out questions");
        }
    }

    /// Drops per-run (and unshared agent) in-memory state once a run has ended or been deleted.
    pub(crate) async fn evict_run_maps(
        &self,
        run: &Run,
        tasks: &[Task],
        include_locks_and_contexts: bool,
    ) {
        let task_ids: std::collections::HashSet<TaskId> = tasks.iter().map(|t| t.id).collect();
        lock_unpoisoned(&self.stage_wakeups).remove(&run.id);
        if !task_ids.is_empty() {
            lock_unpoisoned(&self.bounces).retain(|(task_id, _), _| !task_ids.contains(task_id));
            lock_unpoisoned(&self.review_reminders)
                .retain(|(task_id, _, _)| !task_ids.contains(task_id));
        }
        if !include_locks_and_contexts {
            return;
        }
        lock_unpoisoned(&self.scheduled_rounds).retain(|(_, run_id)| *run_id != run.id);
        lock_unpoisoned(&self.land_cleanup).retain(|_, run_id| *run_id != run.id);

        let mut agent_ids: std::collections::HashSet<AgentId> = std::iter::once(run.planner)
            .chain(std::iter::once(run.config.worker))
            .chain(run.config.reviewer)
            .chain(run.config.team.iter().copied())
            .collect();
        for task in tasks {
            agent_ids.extend(task.issuer);
            agent_ids.extend(task.assignee);
            agent_ids.extend(task.reviewer);
        }
        if !agent_ids.is_empty() {
            let active_claims: std::collections::HashSet<AgentId> = self
                .store
                .list_claims(None)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.run_id != run.id)
                .map(|c| c.agent_id)
                .collect();
            let mut contexts = lock_unpoisoned(&self.contexts);
            for agent_id in agent_ids {
                if !active_claims.contains(&agent_id) {
                    contexts.remove(&agent_id);
                }
            }
        }

        let mut locks = self.locks.lock().await;
        if locks
            .get(&run.id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&run.id);
        }
    }

    pub(crate) fn watch(self: &Arc<Self>) {
        let this = self.clone();
        let mut events = self.bus.subscribe();
        tokio::spawn(async move {
            let mut agent_queues: std::collections::HashMap<AgentId, tokio::task::JoinHandle<()>> =
                std::collections::HashMap::new();
            loop {
                match events.recv().await {
                    Ok(event) => match this.note_running(event) {
                        EventKind::AgentError { id, message } => {
                            crate::engine::lock_unpoisoned(&this.turn_errors).insert(id, message);
                        }
                        EventKind::AgentTurnCompleted {
                            id,
                            message_id,
                            stop_reason,
                        } => {
                            let error = crate::engine::lock_unpoisoned(&this.turn_errors).remove(&id);
                            let error = error.filter(|_| stop_reason == StopReason::Error);
                            let cancelled = stop_reason == StopReason::Cancelled;
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                cloned.on_idle(id, Some(message_id), error, cancelled).await;
                            });
                        }
                        // A session that starts a turn on a task stalled while it held it
                        // (hub restart, a turn that ended unreported) is working again.
                        EventKind::AgentTurnStarted { id, .. } => {
                            crate::engine::lock_unpoisoned(&this.turn_errors).remove(&id);
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                cloned.resume_stalled(id).await;
                            });
                        }
                        EventKind::AgentUpdated { agent } => {
                            let id = agent.id;
                            if agent.archived_at.is_some() {
                                crate::engine::lock_unpoisoned(&this.contexts).remove(&id);
                                crate::engine::lock_unpoisoned(&this.turn_errors).remove(&id);
                            }
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                let left = agent.archived_at.is_some()
                                    && crate::engine::lock_unpoisoned(&cloned.leaving)
                                        .remove(&agent.id);
                                if left && let Err(err) = cloned.lead_left(&agent).await {
                                    tracing::warn!(
                                        agent = %agent.name,
                                        error = %err,
                                        "cannot remove the run checkout"
                                    );
                                }
                                // A move alone leaves retained workspaces intact.
                            });
                        }
                        EventKind::AgentUsage { id, used, .. } => this.record_context(id, used),
                        // The CLI session a teammate works in on a task is the task's segment.
                        EventKind::AgentSessionStarted { id, session_id } => {
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                cloned.note_session(id, session_id).await;
                            });
                        }
                        // Idle is set after the turn's end is published, and only when nothing
                        // is queued: the lead is really between turns here, so its run's
                        // checkpoint is rewritten now rather than by the next clock tick.
                        // In the background: it reads every run, and must not hold up the
                        // event this one is about.
                        EventKind::AgentStatusChanged {
                            id,
                            to: AgentStatus::Idle,
                            ..
                        } => {
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                // What waited for this teammate (a task, a review) starts now.
                                cloned.retry_waiting(id).await;
                                cloned.settle_continuation(id).await;
                                // A landing waited for this turn to end to remove its checkout.
                                let landed =
                                    crate::engine::lock_unpoisoned(&cloned.land_cleanup).remove(&id);
                                if let Some(run) = landed {
                                    cloned.cleanup_after_land(run).await;
                                }
                            });
                        }
                        EventKind::AgentStatusChanged {
                            id,
                            to: AgentStatus::Error,
                            ..
                        } => {
                            let error = crate::engine::lock_unpoisoned(&this.turn_errors).remove(&id);
                            // A process that died says nothing about its turn: no id to match.
                            let cloned = this.clone();
                            spawn_for_agent(&mut agent_queues, id, async move {
                                cloned.on_idle(id, None, error, false).await;
                            });
                        }
                        EventKind::AgentExited { id, .. } => {
                            crate::engine::lock_unpoisoned(&this.turn_errors).remove(&id);
                        }
                        _ => {}
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "orchestrator fell behind on events");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    /// The task an agent is working on or reviewing, if any.
    pub(crate) async fn task_for_agent(&self, agent: AgentId) -> Option<(Run, Task)> {
        let runs = self.store.list_runs().await.ok()?;
        for run in runs.into_iter().filter(|r| r.status == RunStatus::Running) {
            let tasks = self.store.list_tasks(run.id).await.ok()?;
            if let Some(task) = tasks
                .into_iter()
                .find(|t| t.assignee == Some(agent) || t.reviewer == Some(agent))
            {
                return Some((run, task));
            }
        }
        None
    }

    /// An assignee began a turn: its task, if stalled, is running again (like `task_progress`).
    pub(crate) async fn resume_stalled(&self, agent: AgentId) {
        let Some((run, task)) = self.task_for_agent(agent).await else {
            return;
        };
        if task.assignee != Some(agent) || task.status != TaskStatus::Stalled {
            return;
        }
        let _guard = self.lock(run.id).await;
        let Ok(mut task) = self.store.get_task(task.id).await else {
            return;
        };
        if task.assignee != Some(agent) || task.status != TaskStatus::Stalled {
            return;
        }
        if let Err(err) = self.transition(&mut task, TaskStatus::Running).await {
            tracing::warn!(task = %task.key, error = %err, "cannot resume a stalled task");
        }
    }

    /// An agent's turn ended (or it crashed) while its task still waits for its report. The
    /// run is recorded; a platform fault is retried where trying again may help, and one that
    /// a retry cannot fix (`agent_error`) stops the task and says why. The task itself never
    /// counts as done because a run ended.
    async fn on_idle(
        &self,
        agent: AgentId,
        turn: Option<MessageId>,
        error: Option<String>,
        cancelled: bool,
    ) {
        let Some((run, task)) = self.task_for_agent(agent).await else {
            return;
        };
        let _guard = self.lock(run.id).await;
        let Ok(mut task) = self.store.get_task(task.id).await else {
            return;
        };
        let issuer = task.issuer_or(run.planner);
        let name = self
            .store
            .get_agent(agent)
            .await
            .map(|a| a.name)
            .unwrap_or_else(|_| agent.to_string());
        if task.reviewer == Some(agent) && task.status == TaskStatus::Reviewing {
            if self
                .review_turn_ended(&task, agent, issuer, cancelled)
                .await
            {
                return;
            }
            self.notice(
                issuer,
                &format!("task:{}", task.id),
                &format!(
                    "{name} ended its turn without a verdict on {} (still reviewing).",
                    brief::task_ref(&task)
                ),
                NoticeClass::Decide,
            )
            .await;
            return;
        }
        if task.assignee != Some(agent) || task.status != TaskStatus::Running {
            return;
        }
        self.turn_ended(&run, &mut task, agent, turn, error, cancelled)
            .await;
    }

    /// After a hub restart sessions resume where the driver can, but nothing is running:
    /// working tasks count as stalled until their issuer looks at them. A task left in
    /// `Verifying` was checked by a hub that is gone; its report is marked `interrupted` (as a
    /// failure: accepting it takes `force`) rather than re-checked, since checks may have side
    /// effects the person did not ask for twice. Its issuer can verify it again (`task_verify`),
    /// rework it or drop it.
    pub(crate) async fn resume(self: &Arc<Self>) -> Result<(), CoreError> {
        for run in self.store.list_runs().await? {
            if run.status != RunStatus::Running {
                continue;
            }
            for mut task in self.store.list_tasks(run.id).await? {
                // A task waiting for its review or for acceptance is not stalled: its brief or its
                // notice comes again (review.rs, `resume_waiting`).
                if matches!(task.status, TaskStatus::Reviewing | TaskStatus::Passed) {
                    self.resume_waiting(&run, &mut task).await?;
                    continue;
                }
                if !matches!(task.status, TaskStatus::Running | TaskStatus::Verifying) {
                    continue;
                }
                // A verification belonged to the hub that started it, and the checks ran in the
                // hub's name, not the worker's: whether that worker is busy and whether the run
                // opts into continuations say nothing about it. It is always settled here, or
                // the task would wait forever on a result that cannot come.
                if task.status == TaskStatus::Verifying {
                    task.report.interrupted = true;
                    task.report.verification = None;
                    self.transition(&mut task, TaskStatus::Passed).await?;
                    self.notice(
                        task.issuer_or(run.planner),
                        &format!("task:{}", task.id),
                        &format!(
                            "The hub restarted while task {} was being verified, so nothing verified it. Look at it, then accept it with force and a reason, verify it again (task_verify), rework it or drop it.",
                            brief::task_ref(&task)
                        ),
                        NoticeClass::Decide,
                    )
                    .await;
                    continue;
                }
                if run.config.policy.continuation.is_some()
                    && let Some(agent) = task.assignee
                    && self.host.is_busy(agent).await
                {
                    continue;
                }
                crate::attempts::close_open(
                    &mut task,
                    TaskRunOutcome::NoReport,
                    Some("the hub restarted while this run was going".into()),
                );
                self.transition(&mut task, TaskStatus::Stalled).await?;
                // Opt-in runs recover through the durable, bounded clock. Restarting
                // must not bypass the cap or enqueue another recovery notice.
                if run.config.policy.continuation.is_some() {
                    continue;
                }
                self.notice(
                    task.issuer_or(run.planner),
                    &format!("task:{}", task.id),
                    &format!(
                        "The hub restarted; task {} is stalled until you decide. You can task_assign it to the same session with fresh: false to make it carry on, or wait: it goes back to running by itself when that session is woken.",
                        brief::task_ref(&task)
                    ),
                    NoticeClass::Decide,
                )
                .await;
            }
        }
        Ok(())
    }
}

/// Spawns `fut` for `agent`, waiting for any earlier in-flight task for the same `agent`
/// so per-agent event order is preserved without ever blocking the broadcast receive loop.
fn spawn_for_agent(
    queues: &mut std::collections::HashMap<AgentId, tokio::task::JoinHandle<()>>,
    agent: AgentId,
    fut: impl std::future::Future<Output = ()> + Send + 'static,
) {
    queues.retain(|_, handle| !handle.is_finished());
    let prev = queues.remove(&agent);
    let handle = tokio::spawn(async move {
        if let Some(prev) = prev {
            let _ = prev.await;
        }
        fut.await;
    });
    queues.insert(agent, handle);
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use crossagents_core::{
        Agent, AgentId, AgentStatus, CoreError, Envelope, EventBus, EventKind, MessageId,
        MessageSource, Run, RunConfig, RunId, RunPolicy, RunStatus, StopReason, Store, Task,
        TaskId, TaskReport, TaskRun, TaskRunOutcome, TaskSpec, TaskStatus,
    };
    use crossagents_store_sqlite::SqliteStore;
    use serde_json::{Value, json};
    use tokio::sync::Notify;

    use crate::engine::{Orchestrator, OrchestratorConfig};
    use crate::host::AgentHost;
    use crate::verify::ShellVerifier;
    use crate::workspace::InPlaceWorkspaces;

    struct BlockingQueueCheckHost {
        slow_agent: AgentId,
        started: Notify,
        release: Notify,
    }

    #[async_trait]
    impl AgentHost for BlockingQueueCheckHost {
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
        async fn has_queued(&self, agent: AgentId) -> bool {
            if agent == self.slow_agent {
                self.started.notify_one();
                self.release.notified().await;
            }
            false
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

    fn make_run_and_task(
        lead: AgentId,
        worker: AgentId,
        repo: &Path,
        key: &str,
    ) -> (Run, Task) {
        let now = Utc::now();
        let run = Run {
            origin_chat_id: None,
            work_id: None,
            continuation: None,
            id: RunId::new(),
            title: format!("run-{key}"),
            request: "do it".into(),
            planner: lead,
            status: RunStatus::Running,
            config: RunConfig {
                worker,
                reviewer: None,
                auto_approve: true,
                max_attempts: 3,
                team: vec![worker],
                policy: RunPolicy::default(),
            },
            repo: repo.to_path_buf(),
            base_branch: "main".into(),
            branch: format!("crossagents/{key}"),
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
            created_at: now,
            updated_at: now,
        };
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: key.into(),
            title: format!("task {key}"),
            spec: TaskSpec {
                goal: "work".into(),
                ..TaskSpec::default()
            },
            depends_on: Vec::new(),
            issuer: Some(lead),
            assignee: Some(worker),
            reviewer: None,
            worker_template: Some(worker),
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
            runs: vec![TaskRun {
                index: 1,
                started_at: now,
                ended_at: None,
                outcome: TaskRunOutcome::Running,
                agent: Some(worker),
                message: None,
                note: None,
                retried: false,
            }],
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
        (run, task)
    }

    #[tokio::test]
    async fn watch_offloads_on_idle_without_blocking_other_agents_and_preserves_order() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let bus = Arc::new(EventBus::new(store.clone()));

        let lead = make_agent("Ada", &repo);
        let worker_a = make_agent("Rex", &repo);
        let worker_b = make_agent("Ivy", &repo);
        for a in [&lead, &worker_a, &worker_b] {
            store.insert_team_agent(a).await.unwrap();
        }
        let (run_a, task_a) = make_run_and_task(lead.id, worker_a.id, &repo, "a");
        let (run_b, task_b) = make_run_and_task(lead.id, worker_b.id, &repo, "b");
        store.insert_run(&run_a).await.unwrap();
        store.insert_run(&run_b).await.unwrap();
        store.insert_task(&task_a).await.unwrap();
        store.insert_task(&task_b).await.unwrap();

        let host = Arc::new(BlockingQueueCheckHost {
            slow_agent: worker_a.id,
            started: Notify::new(),
            release: Notify::new(),
        });
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            bus.clone(),
            host.clone(),
            Arc::new(InPlaceWorkspaces),
            Arc::new(ShellVerifier::default()),
            OrchestratorConfig {
                worktrees: home.path().join("worktrees"),
                locks: home.path().join("locks"),
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        orchestrator.watch();

        bus.publish(EventKind::AgentTurnCompleted {
            id: worker_a.id,
            message_id: MessageId::new(),
            stop_reason: StopReason::Cancelled,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), host.started.notified())
            .await
            .expect("slow agent's on_idle should start");

        // While worker_a is blocked inside on_idle, worker_b's completion and worker_a's
        // subsequent turn-started event are queued; worker_b finishes immediately, and
        // worker_a's resume_stalled waits behind worker_a's on_idle in strict order.
        bus.publish(EventKind::AgentTurnCompleted {
            id: worker_b.id,
            message_id: MessageId::new(),
            stop_reason: StopReason::Cancelled,
        })
        .await
        .unwrap();
        bus.publish(EventKind::AgentTurnStarted {
            id: worker_a.id,
            message_id: MessageId::new(),
        })
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if store.get_task(task_b.id).await.unwrap().status == TaskStatus::Stalled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("other agent must settle without waiting for blocked on_idle");

        // Release worker_a's on_idle (which stalls task_a), then the queued AgentTurnStarted
        // resumes task_a back to Running.
        host.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let current = store.get_task(task_a.id).await.unwrap();
                if current.status == TaskStatus::Running
                    && current.runs.last().is_some_and(|r| r.outcome == TaskRunOutcome::NoReport)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("per-agent ordering must stall first and resume second");
    }
}
