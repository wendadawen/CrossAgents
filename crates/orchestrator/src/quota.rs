//! Quota-aware seating (docs/tasks/DOGFOOD.md §5): a task's worker is the teammate it is for,
//! on an account that has quota left; when no account of that vendor has, another teammate
//! of the team takes it (with a handoff card); when none can, the task waits and says why.
//! A worker that hits its limit mid-task hands the task over the same way. Each move is
//! said in the run. Nothing is cloned: the teammate itself does the work, in a segment of
//! its own life on the task (docs/tasks: 队员就是一个人、一个对话).

use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, EventKind, HandoffKind, Run, RunStatus, SegmentPlan,
    SegmentSession, Task, TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;
use crate::host::{Route, RouteMode};

impl Orchestrator {
    /// Seats the teammate that works on `task` (as `role`): `template`, the teammate the task
    /// is for, on an account with quota left; else another teammate of the team (`Teammate`);
    /// else it is an error that says why, and the task waits. `session` is how it takes the
    /// task: a new CLI session (the account may then be another login of the same vendor) or
    /// its own conversation (which lives on its own account, so only that one will do).
    /// Returns the teammate seated, the one the task was for, and why it did not go as
    /// planned (said in `task.progress`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn routed_worker(
        &self,
        run: &Run,
        task: &mut Task,
        template: AgentId,
        role: ClaimRole,
        session: SegmentSession,
        restore: bool,
        limited: Option<AgentId>,
    ) -> Result<(Agent, AgentId, Option<String>), CoreError> {
        let mut team: Vec<AgentId> = run.config.team.clone();
        if !team.contains(&run.config.worker) {
            team.push(run.config.worker);
        }
        let keeps = session == SegmentSession::Keep;
        // Its own conversation keeps the vendor's prompt cache on its account, so it moves
        // only when there is hardly any quota left (magpie-lancer §2.2); a new session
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
        let seat = self.store.get_agent(&crossagents_core::AgentKey::Id(member)).await?;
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
        // How this dispatch chose its account, for `run trace` (magpie-lancer §2.8).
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
    pub async fn rate_limited(&self, agent: AgentId, why: &str) -> Result<(), CoreError> {
        let Some((run, task)) = self.task_for_agent(agent).await else {
            return Ok(());
        };
        if task.assignee != Some(agent) || run.status != RunStatus::Running {
            return Ok(());
        }
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(task.id).await?;
        if task.assignee != Some(agent)
            || !matches!(task.status, TaskStatus::Running | TaskStatus::Stalled)
        {
            return Ok(());
        }
        let template = task.worker_template.unwrap_or(run.config.worker);
        let mut team: Vec<AgentId> = run.config.team.clone();
        team.push(run.config.worker);
        let decision = self
            .host
            .route(template, &team, Some(agent), route_mode(&task))
            .await;
        if matches!(decision.route, Route::Same | Route::Exhausted { .. }) {
            self.notice(
                run.planner,
                &format!("task:{}:route", task.id),
                &format!(
                    "{}: its worker hit its quota ({why}) and no other account or teammate has quota left.",
                    brief::task_ref(&task)
                ),
                crossagents_core::NoticeClass::Decide,
            )
            .await;
            return Ok(());
        }
        let _ = self.host.interrupt(agent).await;
        // The teammate itself goes on, in a new session on the account with quota (or
        // another teammate takes over): its turn has to be over before it moves.
        self.wait_idle(agent).await;
        let left = self.left_by_worker(&run, &task, Some(agent)).await;
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            Some(agent),
            crossagents_core::HandoffOutcome::Reassigned,
        );
        // The run lets go of it: home (the teammate), or archived (a session cloned for the
        // task before teammates did the work themselves).
        self.let_go_task(run.id, task.id, Some(ClaimRole::Worker))
            .await;
        let (worker, cloned, rerouted) = match self
            .routed_worker(
                &run,
                &mut task,
                template,
                ClaimRole::Worker,
                SegmentSession::New,
                false,
                Some(agent),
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
                HandoffKind::Reroute,
                left,
                &worker,
                template_name,
                Some(reason),
            )
            .await?;
        let issuer = task.issuer_or(run.planner);
        self.notify_dispatched(issuer, &task, &card).await;
        let mut opening = brief::handover(&task, &card);
        if let Some(pushed) = self.expertise_brief(&worker, &task).await {
            opening = format!("{opening}\n\n{pushed}");
        }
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
/// routing holds on to its account longer (magpie-lancer §2.2).
fn route_mode(task: &Task) -> RouteMode {
    if task.attempts > 1 || !task.report.rework.is_empty() {
        RouteMode::Rework
    } else {
        RouteMode::Fresh
    }
}
