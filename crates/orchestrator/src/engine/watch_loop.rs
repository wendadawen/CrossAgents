//! Run completion, lead commits, task failure notices, event-bus watcher, and hub-restart recovery.

use std::sync::Arc;

use crossagents_core::{
    AgentId, AgentKey, AgentStatus, CoreError, EventKind, MessageId, NoticeClass, Run, RunStatus,
    StopReason, Task, TaskRunOutcome, TaskStatus,
};

use crate::brief;

use super::Orchestrator;

impl Orchestrator {
    /// Completed when every task merged, or when some did not but the run branch changes
    /// something and the project's checks passed on it: the lead took over what the tasks
    /// left. Otherwise failed. `changed` is `has_changes`.
    pub(crate) async fn finish_run(
        &self,
        run: &mut Run,
        tasks: &[Task],
        changed: bool,
    ) -> Result<(), CoreError> {
        let merged = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Merged)
            .count();
        let missed = tasks.len() - merged;
        let checked = changed && crate::verify::all_passed(&run.checks);
        let (status, note) = match missed {
            0 => (RunStatus::Completed, None),
            _ if checked => (
                RunStatus::Completed,
                Some(format!(
                    "{missed} of {} tasks did not merge; the run branch has the rest and passed the checks",
                    tasks.len()
                )),
            ),
            _ => (
                RunStatus::Failed,
                Some(format!("{missed} of {} tasks did not merge", tasks.len())),
            ),
        };
        // Ending scheduling does not end the conversation or discard its workspace.
        // Release occupancy without moving or archiving the lead. Explicit cleanup owns
        // those operations; a future run_next can claim this session and reuse its tree.
        for claim in self.store.list_claims(Some(run.id)).await? {
            self.store.release_agent(claim.agent_id, run.id).await?;
        }
        self.set_run_status(run, status, note).await?;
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

    /// Whether the run brings anything into its base: a merged task, or the lead's own
    /// commits — or, for a lead working in the person's directory, what differs there.
    pub(crate) async fn has_changes(&self, run: &Run, tasks: &[Task]) -> Result<bool, CoreError> {
        if tasks.iter().any(|t| t.status == TaskStatus::Merged) {
            return Ok(true);
        }
        if run.leads_in_place() {
            if !run.versioned() {
                return Ok(false);
            }
            let dir = self.integration_path(run);
            if !dir.exists() {
                return Ok(false);
            }
            return Ok(!self
                .ws_for(run)
                .changed_files(&dir, &run.base_branch)
                .await?
                .is_empty());
        }
        let diff = self
            .ws_for(run)
            .branch_diff(&run.repo, &run.base_branch, &run.branch)
            .await?;
        Ok(!diff.trim().is_empty())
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
        self.running.lock().unwrap().push(&event);
        event.kind
    }

    pub fn watch(self: &Arc<Self>) {
        let this = self.clone();
        let mut events = self.bus.subscribe();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => match this.note_running(event) {
                        EventKind::AgentError { id, message } => {
                            this.turn_errors.lock().unwrap().insert(id, message);
                        }
                        EventKind::AgentTurnCompleted {
                            id,
                            message_id,
                            stop_reason,
                        } => {
                            let error = this.turn_errors.lock().unwrap().remove(&id);
                            let error = error.filter(|_| stop_reason == StopReason::Error);
                            let cancelled = stop_reason == StopReason::Cancelled;
                            this.on_idle(id, Some(message_id), error, cancelled).await
                        }
                        // A session that starts a turn on a task stalled while it held it
                        // (hub restart, a turn that ended unreported) is working again.
                        EventKind::AgentTurnStarted { id, .. } => {
                            let this = this.clone();
                            tokio::spawn(async move { this.resume_stalled(id).await });
                        }
                        EventKind::AgentUpdated { agent } => {
                            let this = this.clone();
                            tokio::spawn(async move {
                                let left = agent.archived_at.is_some()
                                    && this.leaving.lock().unwrap().remove(&agent.id);
                                if left && let Err(err) = this.lead_left(&agent).await {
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
                            let this = this.clone();
                            tokio::spawn(async move { this.note_session(id, session_id).await });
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
                            let this = this.clone();
                            tokio::spawn(async move {
                                // What waited for this teammate (a task, a review) starts now.
                                this.retry_waiting(id).await;
                                this.settle_continuation(id).await;
                                // A landing waited for this turn to end to remove its checkout.
                                let landed = this.land_cleanup.lock().unwrap().remove(&id);
                                if let Some(run) = landed {
                                    this.cleanup_after_land(run).await;
                                }
                            });
                        }
                        EventKind::AgentStatusChanged {
                            id,
                            to: AgentStatus::Error,
                            ..
                        } => {
                            let error = this.turn_errors.lock().unwrap().remove(&id);
                            // A process that died says nothing about its turn: no id to match.
                            this.on_idle(id, None, error, false).await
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
            .get_agent(&AgentKey::Id(agent))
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
    pub async fn resume(self: &Arc<Self>) -> Result<(), CoreError> {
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
                if !matches!(
                    task.status,
                    TaskStatus::Running
                        | TaskStatus::Verifying
                        | TaskStatus::Retrying
                        | TaskStatus::Escalated
                ) {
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
                if task.status == TaskStatus::Running {
                    crate::attempts::close_open(
                        &mut task,
                        TaskRunOutcome::NoReport,
                        Some("the hub restarted while this run was going".into()),
                    );
                    self.transition(&mut task, TaskStatus::Stalled).await?;
                } else {
                    // Left over from the fixed pipeline: hand it to the issuer as done.
                    task.status = TaskStatus::Stalled;
                    task.updated_at = chrono::Utc::now();
                    self.store.update_task(&task).await?;
                }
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
