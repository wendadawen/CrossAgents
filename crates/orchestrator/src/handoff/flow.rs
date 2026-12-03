use std::collections::HashSet;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, EventKind, Handoff, HandoffId, HandoffKind, NoticeClass,
    PlannedTask, Run, Task, TaskSpec, TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;

use super::{
    Left, MAX_BOUNCES, NextStep, ReviewReturn, Route, Target, next_of, on_reject_of, planned,
    route_names, route_problems,
};

pub(crate) struct HandoffSpec<'a> {
    pub(crate) kind: HandoffKind,
    pub(crate) left: Left,
    pub(crate) worker: &'a Agent,
    pub(crate) template: Option<String>,
    pub(crate) reason: Option<String>,
}

impl Orchestrator {
    /// A first assignment: from the issuer, with the files the spec allows.
    pub(crate) async fn left_by_issuer(&self, run: &Run, task: &Task) -> Left {
        let issuer = task.issuer_or(run.planner);
        Left {
            from: Some(issuer),
            from_name: self.name_of(issuer).await,
            files: task.spec.scope.allow.clone(),
            ..Left::default()
        }
    }

    /// What the task's worker until now (`worker`) leaves: the files it changed, its last
    /// word, the question it is still waiting on. Read before the worker is removed and
    /// before the task is changed for the next one.
    pub(crate) async fn left_by_worker(
        &self,
        run: &Run,
        task: &Task,
        worker: Option<AgentId>,
    ) -> Left {
        let files = match self.changed_files(run, task).await {
            Ok(files) => files,
            Err(err) => {
                tracing::warn!(task = %task.key, error = %err, "cannot list the files a handoff carries");
                Vec::new()
            }
        };
        // Who the person knew the worker as: the one the last handoff named, else the one the
        // task was planned for.
        let from_name = match task.handoffs.last() {
            Some(last) => Some(last.to_name.clone()),
            None => {
                self.name_of(task.worker_template.unwrap_or(run.config.worker))
                    .await
            }
        };
        // Its own last word: a handoff clears what the worker before said, and the progress
        // it leaves (why the task changed hands) is the hub's, not this worker's.
        let said_by_hub = task.handoffs.last().and_then(|h| h.reason.as_ref());
        let progress = task.progress.clone().filter(|p| Some(p) != said_by_hub);
        Left {
            from: worker,
            from_name,
            files,
            summary: task.report.summary.clone().or(progress),
            open_questions: task.report.question.iter().cloned().collect(),
            context_tokens: worker.and_then(|w| self.context_of(w)),
        }
    }

    async fn changed_files(&self, run: &Run, task: &Task) -> Result<Vec<String>, CoreError> {
        let dir = task
            .worktree
            .clone()
            .ok_or_else(|| CoreError::Conflict(format!("#{} has no worktree", task.key)))?;
        if !dir.exists() {
            return Err(CoreError::Conflict(format!(
                "the worktree of #{} is gone: {}",
                task.key,
                dir.display()
            )));
        }
        let (base, _) = self.base_of(run, task).await?;
        self.ws_for(run).changed_files(&dir, &base).await
    }

    /// Records the card on `task` and announces it. Called once `worker` has the task and
    /// before its first message is sent. `template` is the teammate the task was for, `None`
    /// when `worker` is who it was for.
    pub(crate) async fn hand_off(
        &self,
        run: &Run,
        task: &mut Task,
        spec: HandoffSpec<'_>,
    ) -> Result<Handoff, CoreError> {
        let HandoffSpec {
            kind,
            left,
            worker,
            template,
            reason,
        } = spec;
        let decisions = task
            .spec
            .interfaces
            .iter()
            .chain(&task.report.rework)
            .cloned()
            .collect();
        let card = Handoff {
            id: HandoffId::new(),
            run_id: run.id,
            task_id: task.id,
            task_key: task.key.clone(),
            kind,
            from: left.from,
            from_name: left.from_name,
            to: worker.id,
            // The name to message it by; where it came from goes alongside.
            to_name: worker.name.clone(),
            template: template.filter(|t| *t != worker.name),
            reason,
            goal: task.spec.goal.clone(),
            files: left.files,
            summary: left.summary,
            decisions,
            open_questions: left.open_questions,
            context_tokens: left.context_tokens,
            // How it was taken: in a new CLI session, or in the conversation the teammate has.
            fresh: crate::engine::worker_session(task) == crossagents_core::SegmentSession::New,
            outcome: None,
            at: Utc::now(),
        };
        task.handoffs.push(card.clone());
        // What the worker before reported is on the card now; left on the task, it would read
        // as the new worker's (and travel on the next card under its name). Until the new
        // one says something, the task's line says why it changed hands.
        task.report.summary = None;
        task.report.failure = None;
        task.progress = card.reason.clone();
        task.updated_at = Utc::now();
        self.store.update_task(task).await?;
        self.publish(EventKind::TaskHandedOff {
            run_id: run.id,
            handoff: card.clone(),
        })
        .await;
        Ok(card)
    }

    pub(crate) async fn name_of(&self, agent: AgentId) -> Option<String> {
        self.store.get_agent(agent).await.ok().map(|a| a.name)
    }

    // -----------------------------------------------------------------------------------
    // Workflow handoffs

    /// Checks the routing a plan or a task sets, before anything it says takes effect: a
    /// `next` or `on_reject` that names no step of the run (or of the plan) and no teammate
    /// the run can hand work to, one that names the task itself, and a `next` step in an
    /// earlier stage — which the stage gate would never release. `Err` lists every problem,
    /// so one answer fixes them all.
    ///
    /// `plan_submit`, `task_create` and `task_update` call it; nothing is created or changed
    /// when it refuses. A teammate is named from [`Self::handoff_scope`] only.
    pub(crate) async fn check_routes(
        &self,
        run: &Run,
        tasks: &[PlannedTask],
    ) -> Result<(), String> {
        let scope = self
            .handoff_scope(run)
            .await
            .map_err(|err| err.to_string())?;
        let keys: HashSet<&str> = tasks.iter().map(|task| task.key.as_str()).collect();
        let mut sessions = Vec::new();
        let mut problems = Vec::new();
        for name in route_names(tasks) {
            // A step key wins over a teammate of the same name; it is not an address.
            if keys.contains(name.as_str()) {
                continue;
            }
            match self
                .resolve_address(&name, &scope)
                .await
                .map_err(|err| err.to_string())?
            {
                crate::tools::address::Resolved::One(_) => sessions.push(name),
                crate::tools::address::Resolved::Ambiguous(count) => {
                    problems.push(format!(
                        "{name:?} names {count} teammates; pass an agent id"
                    ));
                }
                crate::tools::address::Resolved::OutOfScope(_) => {}
            }
        }
        problems.extend(route_problems(tasks, &sessions));
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n"))
        }
    }

    /// Rewrites a teammate name in `next` / `on_reject` to that teammate's id.
    /// A step key is left as written. Called once the route has been accepted, so the
    /// stored task keeps an id and a later rename does not retarget the handoff.
    pub(crate) async fn bind_routes(
        &self,
        run: &Run,
        tasks: &mut [PlannedTask],
        existing: &[Task],
    ) -> Result<(), CoreError> {
        let keys: HashSet<String> = tasks
            .iter()
            .map(|task| task.key.clone())
            .chain(existing.iter().map(|task| task.key.clone()))
            .collect();
        for task in tasks.iter_mut() {
            self.bind_route_fields(run, &keys, &mut task.spec).await?;
        }
        Ok(())
    }

    pub(crate) async fn bind_route_fields(
        &self,
        run: &Run,
        keys: &HashSet<String>,
        spec: &mut TaskSpec,
    ) -> Result<(), CoreError> {
        let scope = self.handoff_scope(run).await?;
        for field in [&mut spec.next, &mut spec.on_reject] {
            let Some(raw) = field.clone() else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = trimmed.strip_prefix('#').map(str::trim).unwrap_or(trimmed);
            if trimmed.starts_with('#') || keys.contains(key) {
                continue;
            }
            match self.resolve_address(trimmed, &scope).await? {
                crate::tools::address::Resolved::One(agent) => {
                    *field = Some(agent.id.to_string());
                }
                crate::tools::address::Resolved::Ambiguous(count) => {
                    return Err(CoreError::Conflict(format!(
                        "{trimmed:?} names {count} teammates; pass an agent id"
                    )));
                }
                crate::tools::address::Resolved::OutOfScope(_) => {
                    return Err(CoreError::Conflict(format!(
                        "{trimmed:?} names no teammate of this run"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Whether the same work has gone back to `target` [`MAX_BOUNCES`] times already: then
    /// it stops there, with the lead told why.
    async fn bounce_stopped(&self, run: &Run, task: &Task, target: &Target) -> bool {
        let key = (task.id, target.name());
        let count = crate::engine::lock_unpoisoned(&self.bounces)
            .get(&key)
            .copied()
            .unwrap_or(0);
        if count < MAX_BOUNCES {
            return false;
        }
        self.notice(
            task.issuer_or(run.planner),
            &format!("task:{}:bounce", task.id),
            &format!(
                "#{} has gone back to {} {count} times already; the hub stops here and it stays as it is. Change what is asked of it, or task_assign it elsewhere.",
                task.key,
                target.name()
            ),
            crossagents_core::NoticeClass::Decide,
        )
        .await;
        true
    }

    fn record_bounce(&self, task: &Task, target: &Target) {
        let key = (task.id, target.name());
        *crate::engine::lock_unpoisoned(&self.bounces)
            .entry(key)
            .or_default() += 1;
    }

    /// Where a send-back would go, worked out before anything moves.
    async fn route_back(&self, run: &Run, task: &Task) -> Result<Route, CoreError> {
        let Some(raw) = on_reject_of(task) else {
            return Ok(Route::None);
        };
        let tasks = self.store.list_tasks(run.id).await?;
        let Some(target) = Target::of(raw, &tasks) else {
            return Ok(Route::None);
        };
        let Some(agent) = self.reject_route(run, &tasks, &target).await else {
            return Ok(Route::None);
        };
        if task.worker_template == Some(agent.id) {
            // It is already where it would go: its own worker takes it again.
            return Ok(Route::Own(target));
        }
        Ok(Route::Elsewhere(Box::new(agent), target))
    }

    /// Whether `spec.on_reject` has taken this work back as often as it may: the hub stops
    /// and leaves it as it is, rather than send it round again.
    pub(crate) async fn reject_stopped(&self, run: &Run, task: &Task) -> Result<bool, CoreError> {
        match self.route_back(run, task).await? {
            Route::None => Ok(false),
            Route::Own(target) | Route::Elsewhere(_, target) => {
                Ok(self.bounce_stopped(run, task, &target).await)
            }
        }
    }

    /// Where a review that asks for changes sends the task (`review.rs`): to its own worker
    /// (no route, or one that names it), to another teammate or step the route names, or
    /// nowhere because that route has taken the work back as often as it may.
    pub(crate) async fn review_return(
        &self,
        run: &Run,
        task: &Task,
    ) -> Result<ReviewReturn, CoreError> {
        match self.route_back(run, task).await? {
            Route::None | Route::Own(_) => Ok(ReviewReturn::Own),
            Route::Elsewhere(_, target) => {
                let key = (task.id, target.name());
                let count = crate::engine::lock_unpoisoned(&self.bounces)
                    .get(&key)
                    .copied()
                    .unwrap_or(0);
                if count >= MAX_BOUNCES {
                    Ok(ReviewReturn::Stopped(target.name()))
                } else {
                    Ok(ReviewReturn::Elsewhere)
                }
            }
        }
    }

    /// Records the edge `spec.next` promises: a step that
    /// another task names as its next waits for that task, so a plan writes the workflow
    /// once — in `next` — and not again in `depends_on`.
    pub(crate) async fn link_next(&self, run: &Run) -> Result<(), CoreError> {
        let tasks = self.store.list_tasks(run.id).await?;
        for task in &tasks {
            let Some(raw) = next_of(task) else {
                continue;
            };
            let Some(Target::Step(key)) = Target::of(raw, &tasks) else {
                continue;
            };
            let Some(step) = tasks.iter().find(|t| t.key == key) else {
                continue;
            };
            if step.id == task.id || step.depends_on.contains(&task.key) {
                continue;
            }
            let mut step = step.clone();
            step.depends_on.push(task.key.clone());
            step.updated_at = Utc::now();
            self.store.update_task(&step).await?;
        }
        Ok(())
    }

    /// Puts `spec.next` into effect once `task` is accepted (merged): the step it names is
    /// released — it starts as its other dependencies allow, in the schedule pass that
    /// follows the merge — or, when it names a teammate, the hub opens the step for it. `None`
    /// when the task sets no `next`, or names a step the run does not have: nothing changes.
    pub(crate) async fn after_accept(
        &self,
        run: &Run,
        task: &Task,
    ) -> Result<Option<NextStep>, CoreError> {
        let Some(raw) = next_of(task) else {
            return Ok(None);
        };
        let tasks = self.store.list_tasks(run.id).await?;
        let Some(target) = Target::of(raw, &tasks) else {
            return Ok(None);
        };
        match target {
            Target::Step(key) => {
                let Some(step) = tasks.iter().find(|t| t.key == key) else {
                    tracing::warn!(
                        task = %task.key, next = %key,
                        "spec.next names no step and no teammate of the run"
                    );
                    return Ok(None);
                };
                let to = self.worker_of(step).await;
                if step.status != TaskStatus::Pending {
                    return Ok(Some(NextStep {
                        step: key.clone(),
                        to,
                        opened: false,
                        about: format!(
                            "#{key} is already {:?}: there is nothing to release",
                            step.status
                        ),
                    }));
                }
                // Its step waits for this one: released here, started by the schedule pass
                // that runs once the merge is recorded.
                let mut step = step.clone();
                if step.id != task.id && !step.depends_on.contains(&task.key) {
                    step.depends_on.push(task.key.clone());
                }
                step.updated_at = Utc::now();
                self.store.update_task(&step).await?;
                Ok(Some(NextStep {
                    step: key.clone(),
                    to,
                    opened: false,
                    about: format!("#{key} is released: it starts as its other dependencies allow"),
                }))
            }
            Target::Teammate(id) => {
                let Some(agent) = self.teammate(run, id).await else {
                    tracing::warn!(
                        task = %task.key, next = %id,
                        "spec.next names no step and no teammate of the run"
                    );
                    return Ok(None);
                };
                // The step does not exist yet: the hub opens it from this task's contract —
                // the same work goes on with someone else — and the handoff it starts with
                // carries what this one left.
                let step = self.opened_step(run, task, &tasks, &agent);
                let key = step.key.clone();
                // What the hub opens passes the checks a plan does; a step it cannot open
                // leaves the merge as it is and tells the lead.
                let mut check: Vec<PlannedTask> = tasks.iter().map(planned).collect();
                check.push(planned(&step));
                if let Err(why) = crate::plan::validate(&check) {
                    tracing::warn!(task = %task.key, error = %why, "cannot open the next step");
                    self.notice(
                        task.issuer_or(run.planner),
                        &format!("task:{}:next", task.id),
                        &format!(
                            "#{} was accepted, but the next step for {} cannot be opened: {why}. Add it with task_create.",
                            task.key, agent.name
                        ),
                        crossagents_core::NoticeClass::Decide,
                    )
                    .await;
                    return Ok(None);
                }
                self.store.insert_task(&step).await?;
                self.publish(EventKind::TaskStatusChanged {
                    run_id: run.id,
                    id: step.id,
                    key: step.key.clone(),
                    from: TaskStatus::Pending,
                    to: TaskStatus::Pending,
                    assignee: None,
                })
                .await;
                let about = format!("#{key} is a new step for {}", agent.name);
                self.notice(
                    task.issuer_or(run.planner),
                    &format!("task:{}:next", task.id),
                    &format!(
                        "#{} was accepted; {about}. It starts as its dependencies allow.",
                        task.key
                    ),
                    crossagents_core::NoticeClass::Decide,
                )
                .await;
                Ok(Some(NextStep {
                    step: key,
                    to: agent.name,
                    opened: true,
                    about,
                }))
            }
        }
    }

    /// Whether `spec.on_reject` would hand `task` to someone else: a step or teammate of the
    /// run, not the one the task is for, and not one that has taken it back
    /// [`MAX_BOUNCES`] times already.
    pub(crate) async fn rejects_elsewhere(
        &self,
        run: &Run,
        task: &Task,
    ) -> Result<bool, CoreError> {
        match self.route_back(run, task).await? {
            Route::Elsewhere(_, target) => Ok(!self.bounce_stopped(run, task, &target).await),
            Route::Own(_) | Route::None => Ok(false),
        }
    }

    /// Sends `task` back where `spec.on_reject` says, after `why` sent it back (its issuer's
    /// `task_rework`, a review that failed): the teammate it
    /// names — or of the worker of the step it names — takes it over with `notes`. `None`
    /// when nothing is set, it names something the run does not have, or it names the task's
    /// own worker: then it goes back exactly as before.
    ///
    /// Every send-back along a route is counted: [`MAX_BOUNCES`] of them is all one does.
    pub(crate) async fn send_back(
        &self,
        run: &Run,
        task: &mut Task,
        notes: &str,
        why: &str,
    ) -> Result<Option<String>, CoreError> {
        let route = self.route_back(run, task).await?;
        match route {
            Route::None => return Ok(None),
            Route::Own(target) => {
                self.record_bounce(task, &target);
                return Ok(None);
            }
            Route::Elsewhere(_, ref target) => {
                if self.bounce_stopped(run, task, target).await {
                    return Ok(None);
                }
            }
        }
        let Route::Elsewhere(template, target) = route else {
            return Ok(None);
        };
        if task.worktree.is_none() {
            tracing::warn!(task = %task.key, "spec.on_reject has no worktree to hand back into");
            return Ok(None);
        }
        let issuer = task.issuer_or(run.planner);
        let left = self.left_by_worker(run, task, task.assignee).await;
        // The teammate it goes back to takes it in a new session, in the same worktree. One
        // that cannot now (busy, out of quota) leaves it with its own worker, as it would
        // go back without `on_reject`; its issuer is told.
        let plan = crossagents_core::SegmentPlan::new(crossagents_core::SegmentSession::New);
        if let Err(err) = self
            .take_self(run, task, &template, ClaimRole::Worker, false, &plan)
            .await
        {
            self.notice(
                issuer,
                &format!("task:{}", task.id),
                &format!(
                    "{}: on_reject names {}, who cannot take it now ({err}); it goes back to its own worker.",
                    brief::task_ref(task),
                    template.name
                ),
                NoticeClass::Silent,
            )
            .await;
            return Ok(None);
        }
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            task.assignee,
            crossagents_core::HandoffOutcome::Reassigned,
        );
        if let Some(old) = task.assignee.take()
            && let Err(err) = self.let_go(run.id, old).await
        {
            tracing::warn!(task = %task.key, error = %err, "cannot let go of the worker before");
        }
        let worker = self.store.get_agent(template.id).await?;
        task.worker_session = None;
        task.worker_template = Some(template.id);
        task.worker_fresh = true;
        task.worker_restore = false;
        task.assignee = Some(worker.id);
        task.report.question = None;
        if task.status != TaskStatus::Running {
            self.transition(task, TaskStatus::Running).await?;
        } else {
            task.updated_at = Utc::now();
            self.store.update_task(task).await?;
        }
        let reason = match notes.trim() {
            "" => why.to_owned(),
            notes => format!("{why}: {notes}"),
        };
        let card = self
            .hand_off(
                run,
                task,
                HandoffSpec {
                    kind: HandoffKind::Reassign,
                    left,
                    worker: &worker,
                    template: Some(template.name.clone()),
                    reason: Some(reason),
                },
            )
            .await?;
        self.notify_dispatched(issuer, task, &card).await;
        let machine = crate::machine::current_async().await;
        let opening = brief::handover_with(task, &card, &machine);
        let envelope = self.relay_envelope(issuer, opening);
        crate::attempts::begin(task, Some(worker.id), Some(envelope.id));
        task.updated_at = Utc::now();
        self.store.update_task(task).await?;
        self.send_in_background(worker.id, envelope);
        self.record_bounce(task, &target);
        Ok(Some(worker.name))
    }
}
