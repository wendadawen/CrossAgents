//! Task scheduling, worktree/segment dispatch, and round session renewal.

use chrono::Utc;
use crossagents_core::{
    AgentId, ClaimRole, CoreError, EventKind, HandoffKind, NoticeClass, Run, RunStatus,
    SegmentSession, Task, TaskStatus,
};

use crate::brief;
use crate::host::AgentHost;
use crate::plan;
use crate::workspace::worktree_path;

use super::{Orchestrator, short};

impl Orchestrator {
    /// Starts every task that can start; finishes the run when nothing is left.
    pub(crate) async fn schedule(&self, run: &mut Run) -> Result<(), CoreError> {
        self.schedule_reporting(run).await.map(|_| ())
    }

    /// [`Self::schedule`], returning the tasks that could not start because the session
    /// they name to work on them itself would not take them now (`#key: why`). Those stay
    /// pending, their issuer is told, and the next schedule tries again.
    pub(crate) async fn schedule_reporting(&self, run: &mut Run) -> Result<Vec<String>, CoreError> {
        let mut refused = Vec::new();
        if run.status != RunStatus::Running {
            return Ok(refused);
        }
        let tasks = self.store.list_tasks(run.id).await?;
        for blocked in plan::blocked_tasks(&tasks) {
            let mut task = blocked.clone();
            task.report.failure = Some("a dependency failed".into());
            self.transition(&mut task, TaskStatus::Cancelled).await?;
        }
        let tasks = self.store.list_tasks(run.id).await?;
        // A stage whose tasks have all ended wakes the lead, before the next one is
        // released.
        self.wake_stages(run, &tasks).await?;
        // Each teammate does one task at a time; a directory outside version control is one
        // place, so one task at a time there whoever does it.
        let roster = self.dispatch_roster(run).await?;
        // Explicit intent survives removal. No worktree or quota routing is started for it;
        // the issuer can give it to a current teammate with task_assign.
        let removed_assignments = tasks
            .iter()
            .filter(|task| task.status == TaskStatus::Pending)
            .filter_map(|task| {
                let member = task.worker_template.filter(|&id| !roster.admits(id))?;
                Some((task, member))
            });
        for (pending, member) in removed_assignments {
            let mut task = pending.clone();
            let name = self.name_of(member).await.unwrap_or_else(|| member.to_string());
            let why = format!("{name} is no longer on this run's team; task_assign it to someone else");
            let progress = format!("{}{why}", crate::segments::NOT_STARTED);
            if task.progress.as_deref() != Some(progress.as_str()) {
                refused.push(self.not_started(run, &mut task, CoreError::Busy(why)).await?);
            }
        }
        for ready in plan::ready_tasks(&tasks, &roster) {
            let mut task = ready.task.clone();
            let mut tries = 0u32;
            loop {
                let Err(err) = self.dispatch_to(run, &mut task, ready.member).await else {
                    break;
                };
                // The teammate it is for cannot take it now (busy, out of quota, a driver that
                // cannot move): the task waits where it is, and its issuer hears why.
                if matches!(err, CoreError::Busy(_)) && task.status == TaskStatus::Pending {
                    refused.push(self.not_started(run, &mut task, err).await?);
                    break;
                }
                let why = format!("cannot start the task: {err}");
                // Offline, a timeout, a directory that could not be prepared: the platform's,
                // and worth another try at once. Nothing was handed over yet.
                if tries < crate::attempts::MAX_INFRA_RETRIES
                    && task.assignee.is_none()
                    && crate::attempts::start_is_retryable(&why)
                {
                    tries += 1;
                    crate::attempts::record_start_failure(&mut task, &why, true);
                    continue;
                }
                crate::attempts::record_start_failure(&mut task, &why, false);
                self.fail_task(run, &mut task, why).await?;
                // fail_task schedules again.
                return Ok(refused);
            }
        }
        // Reviews that waited for a busy reviewer open now that the run moved on.
        self.retry_waiting_reviews(run).await;
        // Every task ended: the lead lands and closes the run (run_land, run_finish).
        let tasks = self.store.list_tasks(run.id).await?;
        if !tasks.is_empty() && tasks.iter().all(|t| t.status.is_terminal()) {
            let merged = tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Merged)
                .count();
            self.notice(
                run.planner,
                &format!("run:{}:ended", run.id),
                &format!(
                    "All {} task(s) of run {} have ended: {merged} merged into {}.",
                    tasks.len(),
                    run.id,
                    self.task_base_branch(run)
                ),
                NoticeClass::RunDone,
            )
            .await;
        }
        Ok(refused)
    }

    /// The teammate `task` is for would not take it now: the task
    /// stays pending, says why, and its issuer hears it.
    async fn not_started(
        &self,
        run: &Run,
        task: &mut Task,
        err: CoreError,
    ) -> Result<String, CoreError> {
        let why = match err {
            CoreError::Conflict(why) | CoreError::Busy(why) | CoreError::Agent(why) => why,
            other => other.to_string(),
        };
        task.progress = Some(format!("{}{why}", crate::segments::NOT_STARTED));
        task.updated_at = Utc::now();
        // Keeps the worktree made for it, for the next try.
        self.store.update_task(task).await?;
        self.notice(
            task.issuer_or(run.planner),
            &format!("task:{}", task.id),
            &format!(
                "Task {} did not start: {why}. It stays pending and is tried again when the run next moves on (or when its teammate is free); or task_assign it to someone else.",
                brief::task_ref(task)
            ),
            NoticeClass::Silent,
        )
        .await;
        Ok(format!("#{}: {why}", task.key))
    }

    pub(crate) async fn dispatch(&self, run: &Run, task: &mut Task) -> Result<(), CoreError> {
        let roster = self.dispatch_roster(run).await?;
        let template = task.worker_template
            .or_else(|| roster.candidates().into_iter().next())
            .ok_or_else(|| CoreError::Busy("no current teammate can take this task".into()))?;
        if !roster.admits(template) {
            return Err(CoreError::Busy("the assigned teammate is no longer on this run's team; task_assign it to someone else".into()));
        }
        self.dispatch_to(run, task, template).await
    }

    async fn dispatch_to(
        &self,
        run: &Run,
        task: &mut Task,
        template: AgentId,
    ) -> Result<(), CoreError> {
        // A lead in the person's directory gives work out from a snapshot and a hub-owned
        // integration worktree: the worker never writes where the lead works.
        if run.leads_in_place() {
            if !run.versioned() {
                return Err(CoreError::Conflict(
                    "this run's lead works in a directory outside version control: nothing there \
                     can be snapshotted, so the hub gives no task out. Do the work yourself"
                        .into(),
                ));
            }
            self.ensure_inplace_base(run).await?;
        }
        let mut setup = None;
        if task.worktree.is_none() && !run.versioned() {
            task.worktree = Some(run.repo.clone());
        } else if task.worktree.is_none() {
            // A dropped attempt may have left its branch or checkout behind (kept while its
            // agent might still be using it): start beside them, never on top of them.
            let mut name = task.key.clone();
            let mut attempt = 1;
            let (path, branch) = loop {
                let path = worktree_path(&self.config.worktrees, &short(run.id), &name);
                let branch = format!("{}-{name}", self.task_base_branch(run));
                if !path.exists() && !self.ws_for(run).has_branch(&run.repo, &branch).await {
                    break (path, branch);
                }
                attempt += 1;
                name = format!("{}-{attempt}", task.key);
            };
            let (base, _) = self.base_of(run, task).await?;
            if base == run.branch {
                // The task starts from what the lead has done so far.
                self.commit_lead(run, &format!("crossagents: {}", run.title))
                    .await?;
            }
            self.ws_for(run)
                .create(&run.repo, &branch, &base, &path)
                .await?;
            // What the project says a fresh worktree needs, before anyone works in it
            // (dependencies).
            setup = Some(
                crate::setup::prepare(
                    &path,
                    &self.config.worktrees,
                    &self.config.locks,
                    &self.config.tool_dirs,
                )
                .await,
            );
            task.worktree = Some(path);
            task.branch = Some(branch);
        }
        // The teammate selected for this dispatch, by the plan or scheduler.
        let left = self.left_by_issuer(run, task).await;
        // The teammate itself does the task, in a segment of its own life on it: a new CLI
        // session with a clean context (the default), or the conversation it has now
        // (`fresh: false`). On an account with quota left, else
        // another teammate; else the task waits and says why.
        let session = worker_session(task);
        let seated = self
            .routed_worker(
                run,
                task,
                crate::quota::RouteSeat {
                    template,
                    role: ClaimRole::Worker,
                    session: session.clone(),
                    restore: task.worker_restore,
                    limited: None,
                },
            )
            .await;
        let (worker, cloned, rerouted) = match seated {
            Ok(seated) => seated,
            Err(err) => {
                // It could not take its conversation there: that execution failed, and the
                // card says why.
                if session == SegmentSession::Keep
                    && let CoreError::Agent(why) = &err
                    && let Ok(me) = self.store.get_agent(template).await
                {
                    self.hand_off(
                        run,
                        task,
                        crate::handoff::HandoffSpec {
                            kind: HandoffKind::Assign,
                            left,
                            worker: &me,
                            template: None,
                            reason: Some(why.clone()),
                        },
                    )
                    .await?;
                    if let Some(card) = task.handoffs.last_mut() {
                        card.fresh = false;
                        card.outcome = Some(crossagents_core::HandoffOutcome::Failed);
                    }
                    self.store.update_task(task).await?;
                }
                // A teammate that cannot take it now is a wait, not a failure of the task.
                return Err(match err {
                    CoreError::Conflict(why) | CoreError::Agent(why) => CoreError::Busy(why),
                    other => other,
                });
            }
        };
        if rerouted.is_none() {
            task.progress = None;
        }
        // A new segment, so no session yet: it is recorded when the session starts.
        task.worker_session = None;
        task.assignee = Some(worker.id);
        // An automatic choice becomes the task's intended worker only after it starts.
        // Its plan row retains the original automatic assignment for the lead.
        if task.worker_template.is_none() {
            task.worker_template = Some(worker.id);
        }
        task.attempts = 1;
        task.nudges = 0;
        // A worktree the hub could not prepare is written on the task itself, not only in a
        // log line, and goes to the worker with the card.
        let setup_note = setup.as_ref().and_then(crate::setup::Prepared::note);
        if let Some(note) = &setup_note {
            task.progress = Some(first_line(note, 200));
        }
        self.transition(task, TaskStatus::Running).await?;
        let (kind, reason) = (HandoffKind::Assign, rerouted);
        // Moved to another teammate than the one it was for, the card says who that was.
        let template_name = if cloned == worker.id {
            None
        } else {
            self.name_of(cloned).await
        };
        let card = self
            .hand_off(
                run,
                task,
                crate::handoff::HandoffSpec {
                    kind,
                    left,
                    worker: &worker,
                    template: template_name,
                    reason,
                },
            )
            .await?;
        // The task as its issuer wrote it, from the issuer.
        let issuer = task.issuer_or(run.planner);
        self.notify_dispatched(issuer, task, &card).await;
        let machine = crate::machine::current_async().await;
        let mut opening = brief::handover_with(task, &card, &machine);
        if let Some(note) = setup_note {
            opening = format!("{opening}\n\n{note}");
        }
        // The run this dispatch starts: the opening message is its turn, and a run that ends
        // without a report is not the task ending.
        let envelope = self.relay_envelope(issuer, opening);
        crate::attempts::begin(task, Some(worker.id), Some(envelope.id));
        task.updated_at = Utc::now();
        self.store.update_task(task).await?;
        self.send_in_background(worker.id, envelope);
        Ok(())
    }

    /// Tells `to` (the task's issuer) who has the task now: `#key 交给 Lyra`. The name is the
    /// teammate's own: a message to it reaches it, whatever task it is on.
    pub(crate) async fn notify_dispatched(
        &self,
        to: AgentId,
        task: &Task,
        card: &crossagents_core::Handoff,
    ) {
        let how = if card.fresh {
            "在它身上开新的一段"
        } else {
            "接着它当前的对话"
        };
        let line = match &card.template {
            Some(planned) => format!(
                "#{} 交给 {}（{how}；原定 {planned}）",
                task.key, card.to_name
            ),
            None => format!("#{} 交给 {}（{how}）", task.key, card.to_name),
        };
        let line = match &card.reason {
            Some(reason) => format!("{line}（{reason}）"),
            None => line,
        };
        self.notice(
            to,
            &format!("task:{}:dispatch", task.id),
            &line,
            NoticeClass::Silent,
        )
        .await;
    }
}

/// How `task`'s worker takes it: in a new CLI session of its own (`fresh: true`), or in the conversation it has now (`fresh: false`).
pub(crate) fn worker_session(task: &Task) -> SegmentSession {
    if task.worker_fresh {
        SegmentSession::New
    } else {
        SegmentSession::Keep
    }
}

/// Ends an agent's session so that the next message opens a new one: the lead's for a round
/// it asked for, a worker's for rework over the context threshold (`crate::rework`). While a
/// turn of the agent runs, this waits for the turn's end on the bus (no polling), for at most
/// `limit`: a turn that asked for the round is one such turn. `false` when the session stays
/// (past the limit, or the host keeps it): the message goes to the session the agent has, and
/// the hub says so in its log.
pub(crate) async fn renew_for_round(
    host: &dyn AgentHost,
    mut events: tokio::sync::broadcast::Receiver<crossagents_core::Event>,
    lead: AgentId,
    limit: std::time::Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        match host.renew_session(lead).await {
            Ok(renewed) => return renewed,
            Err(CoreError::Busy(_)) => {}
            Err(err) => {
                tracing::warn!(agent = %lead, error = %err, "cannot end the agent's session for a new one");
                return false;
            }
        }
        let ended = tokio::time::timeout_at(deadline, async {
            loop {
                match events.recv().await {
                    Ok(event)
                        if matches!(event.kind, EventKind::AgentTurnCompleted { id, .. } if id == lead) =>
                    {
                        return true;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                    // Events were missed, the turn's end may be one of them: look again now.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
                    _ => {}
                }
            }
        })
        .await;
        if ended != Ok(true) {
            tracing::warn!(agent = %lead, "the agent stayed busy past the wait; the message goes to its current session");
            return false;
        }
    }
}

pub(crate) fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else {
        line.to_owned()
    }
}
