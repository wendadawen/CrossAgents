use chrono::Utc;
use crossagents_core::{
    Agent, ClaimRole, CoreError, EventKind, HandoffKind, HandoffOutcome, PlannedTask, RunStatus,
    SegmentPlan, SegmentSession, Task, TaskId, TaskReport, TaskRunOutcome, TaskSpec, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief;
use crate::engine::Orchestrator;
use crate::plan;
use crate::tools::args;

use super::{reason_text, task_json};

impl Orchestrator {
    pub(crate) async fn task_list(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            status: Option<TaskStatus>,
            #[serde(default)]
            mine: bool,
        }
        let a: A = args(input)?;
        let Some((run, tasks)) = self.run_of(caller.id).await? else {
            return Err(CoreError::Conflict("you are in no run".into()));
        };
        let tasks: Vec<Value> = tasks
            .iter()
            .filter(|t| a.status.is_none_or(|s| t.status == s))
            .filter(|t| {
                !a.mine || t.issuer_or(run.planner) == caller.id || t.assignee == Some(caller.id)
            })
            .map(task_json)
            .collect();
        Ok(
            json!({ "run_id": run.id, "run_status": run.status, "run_branch": run.branch, "tasks": tasks }),
        )
    }

    pub(crate) async fn task_get(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        let (run, task) = self.task_arg(caller, &input).await?;
        if let Some(path) = input.get("path") {
            let path = path
                .as_str()
                .ok_or_else(|| CoreError::Conflict("path must be a JSON Pointer string".into()))?;
            let result = task
                .report
                .result
                .as_ref()
                .ok_or_else(|| CoreError::Conflict("task has no result".into()))?;
            return result.pointer(path).cloned().ok_or_else(|| {
                CoreError::Conflict(format!(
                    "result path {path:?} does not exist or is not a valid JSON Pointer"
                ))
            });
        }
        let mut value = task_json(&task);
        value["spec"] = json!(task.spec);
        value["report"] = json!(task.report);
        value["branch"] = json!(task.branch);
        value["worktree"] = json!(task.worktree);
        value["run_branch"] = json!(run.branch);
        value["reviewer"] = json!(task.reviewer);
        value["runs"] = json!(task.runs);
        // Where the workflow goes next and back, and the words it would be started with
        value["handoff"] = self.handoff_preview(&run, &task).await?;
        Ok(value)
    }

    // -----------------------------------------------------------------------------------
    // Creating and changing tasks (issuer / lead)

    /// More tasks for a running run, by its lead. Keys already in the run are returned as
    /// they are (a retried call creates nothing twice).
    pub(crate) async fn task_create(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            tasks: Vec<crate::plan::PlannedTaskInput>,
        }
        let a: A = args(input)?;
        let Some((run, existing)) = self.run_of(caller.id).await? else {
            return Err(CoreError::Conflict("you are in no run".into()));
        };
        // Only the lead adds tasks to the run.
        if run.planner != caller.id {
            return Err(CoreError::Conflict(
                "only the run's lead creates tasks".into(),
            ));
        }
        let parent = None;
        if run.status != RunStatus::Running {
            return Err(CoreError::Conflict(format!(
                "the run is {:?}; before it runs, put tasks in the plan (plan_submit)",
                run.status
            )));
        }
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        let (repeated, new): (Vec<_>, Vec<_>) = a
            .tasks
            .into_iter()
            .partition(|t| existing.iter().any(|e| e.key == t.key));
        // Dependencies may name tasks already in the run.
        if !new.is_empty() {
            let check = plan::validation_set(&new, &existing);
            plan::validate(&check)
                .map_err(|p| CoreError::Conflict(format!("invalid tasks:\n{p}")))?;
            // A `next` or `on_reject` that names nothing, itself, or a step the stage gate
            // could never release is refused before the task exists.
            self.check_routes(&run, &check)
                .await
                .map_err(|p| CoreError::Conflict(format!("invalid tasks:\n{p}")))?;
        }
        let mut resolved = self.resolve_plan_inputs(&run, new).await?;
        self.bind_routes(&run, &mut resolved, &existing).await?;
        let now = Utc::now();
        let mut created = Vec::new();
        for planned in resolved {
            let task = Task {
                id: TaskId::new(),
                run_id: run.id,
                key: planned.key,
                title: planned.title,
                spec: planned.spec,
                depends_on: planned.depends_on,
                issuer: Some(caller.id),
                parent,
                assignee: None,
                reviewer: None,
                worker_template: planned.assignee,
                reviewer_template: planned.reviewer,
                worker_fresh: planned.fresh,
                worker_restore: planned.restore,
                worker_session: None,
                reviewer_session: None,
                model: None,
                effort: None,
                reviewer_fresh: planned.reviewer_fresh,
                status: TaskStatus::Pending,
                attempts: 0,
                runs: Vec::new(),
                nudges: 0,
                branch: None,
                worktree: None,
                report: TaskReport::default(),
                progress: None,
                handoffs: Vec::new(),
                created_at: now,
                updated_at: now,
            };
            self.store.insert_task(&task).await?;
            self.publish(EventKind::TaskStatusChanged {
                run_id: run.id,
                id: task.id,
                key: task.key.clone(),
                from: TaskStatus::Pending,
                to: TaskStatus::Pending,
                assignee: None,
            })
            .await;
            created.push(task.id);
        }
        // A new task's `spec.next` says which step follows which.
        self.link_next(&run).await?;
        let not_started = self.schedule_reporting(&mut run).await?;
        // As scheduling left them: a task that started has its worker and is running. The
        // state before it read as "assignee ignored", and the lead assigned it a second time.
        let mut shown = Vec::with_capacity(created.len());
        for id in created {
            shown.push(task_json(&self.store.get_task(id).await?));
        }
        let created = shown;
        let repeated: Vec<String> = repeated.into_iter().map(|t| t.key).collect();
        Ok(json!({ "created": created, "repeated": repeated, "not_started": not_started }))
    }

    pub(crate) async fn task_update(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            title: Option<String>,
            #[serde(default)]
            spec: Option<TaskSpec>,
            #[serde(default)]
            depends_on: Option<Vec<String>>,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(task.id).await?;
        if task.status.is_terminal() {
            return Err(CoreError::Conflict(format!("#{} has ended", task.key)));
        }
        // Where it sends its work, checked before the change takes effect.
        let mut check: Vec<PlannedTask> = self
            .store
            .list_tasks(run.id)
            .await?
            .iter()
            .map(crate::handoff::planned)
            .collect();
        if let Some(entry) = check.iter_mut().find(|t| t.key == task.key) {
            if let Some(title) = &a.title {
                entry.title = title.clone();
            }
            if let Some(spec) = &a.spec {
                entry.spec = spec.clone();
            }
            if let Some(deps) = &a.depends_on {
                entry.depends_on = deps.clone();
            }
        }
        self.check_routes(&run, &check)
            .await
            .map_err(|p| CoreError::Conflict(format!("#{} was not changed: {p}", task.key)))?;
        if task.report.merged_sha.is_some() {
            return Err(CoreError::Conflict(format!(
                "#{} is already integrated; finish its acceptance",
                task.key
            )));
        }
        let previous_spec = task.spec.clone();
        if let Some(title) = a.title {
            task.title = title;
        }
        if let Some(spec) = a.spec {
            task.spec = spec;
        }
        if let Some(deps) = a.depends_on {
            task.depends_on = deps;
        }
        let keys: std::collections::HashSet<String> =
            check.iter().map(|entry| entry.key.clone()).collect();
        self.bind_route_fields(&run, &keys, &mut task.spec).await?;
        if task.spec != previous_spec {
            let in_flight = task.report.verification.clone();
            task.invalidate_acceptance();
            if matches!(
                task.status,
                TaskStatus::Verifying | TaskStatus::Reviewing | TaskStatus::Passed
            ) {
                task.report.failure =
                    Some("task specification changed; verify the new contract".into());
                if task.status == TaskStatus::Reviewing {
                    let (_, problems) = self
                        .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                        .await;
                    if !problems.is_empty() {
                        return Err(CoreError::Conflict(format!(
                            "cannot close the obsolete review: {}",
                            problems.join(", ")
                        )));
                    }
                    task.reviewer = None;
                    self.transition(&mut task, TaskStatus::Passed).await?;
                } else {
                    // Keep the running round's token until its shell process settles. No
                    // acceptance or new verification can race a still-running check.
                    if task.status == TaskStatus::Verifying {
                        task.report.verification = in_flight;
                    }
                    self.store_task(&mut task).await?;
                }
                self.settle_accept_notice(
                    caller.id,
                    &task,
                    &format!("#{} changed; its previous acceptance is stale.", task.key),
                )
                .await;
            } else {
                self.store_task(&mut task).await?;
            }
        } else {
            self.store_task(&mut task).await?;
        }
        if let Some(worker) = task.assignee {
            let machine = crate::machine::current_async().await;
            self.relay(
                worker,
                caller.id,
                format!(
                    "#{} was changed:\n\n{}",
                    task.key,
                    brief::assignment_with(&task, &machine)
                ),
                None,
            );
        }
        // New dependencies (or a narrower scope) may let it, or another pending task, start
        // now rather than when some other task next ends.
        self.schedule(&mut run).await?;
        let task = self.store.get_task(task.id).await?;
        Ok(task_json(&task))
    }

    /// Gives the task to another teammate. A started task keeps its worktree: the new
    /// worker carries on from what is there.
    pub(crate) async fn task_assign(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            to: String,
            /// Why it changes hands, for the handoff card.
            #[serde(default)]
            reason: Option<String>,
            /// `true` (the default for a teammate that does not have the task yet): `to`
            /// opens a new segment, in a new CLI session. `false`: in the conversation it has
            /// now. Left out for a teammate that already has the
            /// task, it goes on where it is, in its own session (waking a stalled task);
            /// `true` starts it over in a new one.
            #[serde(default)]
            fresh: Option<bool>,
            #[serde(default)]
            restore: bool,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let fresh = a.fresh.unwrap_or(true);
        // A teammate that has the task already goes on where it is unless told to start over.
        let carries_on = a.fresh != Some(true);
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(task.id).await?;
        Self::require_issuer(&run, &task, caller)?;
        if task.report.merged_sha.is_some() && !task.status.is_terminal() {
            return Err(CoreError::Conflict(
                "the task is already integrated; finish its acceptance".into(),
            ));
        }
        if task.status.is_terminal() {
            return Err(CoreError::Conflict(format!("#{} has ended", task.key)));
        }
        let mut scope = self.assignment_scope(&run).await?;
        // Existing claims survive a roster edit. Only the holder of this exact stalled
        // task's worker claim may be addressed outside the current assignment scope.
        let mut resumable = None;
        if carries_on
            && run.status == RunStatus::Running
            && task.status == TaskStatus::Stalled
            && let Some(id) = task.assignee
            && self.store.claim_of(id).await?.is_some_and(|claim| {
                claim.run_id == run.id
                    && claim.task_id == Some(task.id)
                    && claim.role == ClaimRole::Worker
            })
            && self.store.session_domain(id).await? == crossagents_core::SessionDomain::Team
            && self.store.team_work(id).await? == run.work_id
        {
            resumable = Some(id);
            if !scope.iter().any(|agent| agent.id == id) {
                scope.push(self.store.get_agent(id).await?);
            }
        }
        let to = match self.resolve_address(&a.to, &scope).await? {
            crate::tools::address::Resolved::One(agent) => agent,
            crate::tools::address::Resolved::OutOfScope(Some(agent)) => {
                self.require_teammate(&run, &agent).await?;
                return Err(CoreError::Conflict(format!(
                    "{} is not on this run's team",
                    agent.name
                )));
            }
            crate::tools::address::Resolved::OutOfScope(None) => {
                return Err(CoreError::NotFound {
                    kind: "agent",
                    id: a.to,
                });
            }
            crate::tools::address::Resolved::Ambiguous(count) => {
                return Err(CoreError::Conflict(format!(
                    "{:?} names {count} teammates; pass an agent id",
                    a.to.trim()
                )));
            }
        };
        if resumable != Some(to.id) {
            self.require_teammate(&run, &to).await?;
        }
        if let Some(reason) =
            crate::approval::unusable_for(self.store.as_ref(), &to, Some(&run.config.policy))
                .await?
        {
            return Err(CoreError::Conflict(reason));
        }
        // The session already on the task is not moving anywhere: waking it needs none of
        // the checks for taking a task over (re-checked under the lock).
        if !fresh && task.assignee != Some(to.id) {
            self.may_take_self(&run, &to, a.restore).await?;
        }
        if task.status == TaskStatus::Pending {
            // Its first worker gets the card when it starts, if it can start now.
            if task.worker_template != Some(to.id) {
                // The pick of the approval was for the teammate it was for.
                task.model = None;
                task.effort = None;
            }
            task.worker_template = Some(to.id);
            task.worker_fresh = fresh;
            task.worker_restore = a.restore;
            task.progress = None;
            self.store_task(&mut task).await?;
            let not_started = self.schedule_reporting(&mut run).await?;
            let task = self.store.get_task(task.id).await?;
            return Ok(json!({ "task": task_json(&task), "not_started": not_started }));
        }
        if carries_on && task.assignee == Some(to.id) {
            // A stopped task (hub restart, a turn that ended without a report) goes back to
            // the session that still holds it: wake it rather than refuse.
            if task.status != TaskStatus::Stalled {
                return Err(CoreError::Conflict(format!(
                    "{} already works on #{}",
                    to.name, task.key
                )));
            }
            if resumable != Some(to.id) {
                return Err(CoreError::Conflict(format!(
                    "{} no longer holds #{}; give it a new segment or another teammate",
                    to.name, task.key
                )));
            }
            self.transition(&mut task, TaskStatus::Running).await?;
            let envelope = self.relay_envelope(
                caller.id,
                format!(
                    "{}\n\n---\ncarry on with task #{}\ntask_id: {}\nThe task stopped before you reported \
                     (for example the hub restarted). Your work is still in your working directory: \
                     continue it where you left off, and report with `task_complete` when done.",
                    reason_text(a.reason.as_deref()),
                    task.key,
                    task.id
                ),
            );
            crate::attempts::begin(&mut task, Some(to.id), Some(envelope.id));
            self.store_task(&mut task).await?;
            self.send_in_background(to.id, envelope);
            return Ok(task_json(&task));
        }
        let left = self.left_by_worker(&run, &task, task.assignee).await;
        let reason = a
            .reason
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty())
            .or_else(|| task.report.failure.clone());
        let kind = HandoffKind::Reassign;
        // Worktree first: a task that never started has none, and nobody can take it there.
        Self::worktree(&task)?;
        let session = if fresh {
            SegmentSession::New
        } else {
            SegmentSession::Keep
        };
        // What the person picked for the task fits the teammate it was for.
        let own = task.worker_template == Some(to.id);
        let plan = SegmentPlan {
            session,
            model: task.model.clone().filter(|_| own),
            effort: task.effort.clone().filter(|_| own),
            account: None,
        };
        let before = task.assignee;
        // The same teammate again, in a new session (or its own conversation): it leaves its
        // segment first, once its turn is over.
        if before == Some(to.id) {
            let _ = self.host.interrupt(to.id).await;
            self.wait_idle(to.id).await;
            crossagents_core::Handoff::end(&mut task.handoffs, before, HandoffOutcome::Reassigned);
            task.assignee = None;
            if let Err(err) = self.let_go(run.id, to.id).await {
                tracing::warn!(task = %task.key, error = %err, "cannot let go of the worker before");
            }
        }
        // `to` is checked and moved in before the worker before goes: a refusal leaves the
        // task as it was.
        if let Err(err) = self
            .take_self(&run, &task, &to, ClaimRole::Worker, a.restore, &plan)
            .await
        {
            if before == Some(to.id) && task.status == TaskStatus::Running {
                // It had left already: the task is nobody's until it is given again.
                self.transition(&mut task, TaskStatus::Stalled).await?;
            }
            return Err(err);
        }
        // The worker before goes home.
        if before != Some(to.id) {
            crossagents_core::Handoff::end(
                &mut task.handoffs,
                task.assignee,
                HandoffOutcome::Reassigned,
            );
            if let Some(old) = task.assignee.take()
                && let Err(err) = self.let_go(run.id, old).await
            {
                tracing::warn!(task = %task.key, error = %err, "cannot let go of the worker before");
            }
            // The pick of the approval was for the teammate it was for.
            task.model = None;
            task.effort = None;
        }
        let worker = self.store.get_agent(to.id).await?;
        task.worker_session = None;
        task.worker_template = Some(to.id);
        task.worker_fresh = fresh;
        task.worker_restore = a.restore;
        task.assignee = Some(worker.id);
        task.report.question = None;
        if task.status != TaskStatus::Running {
            self.transition(&mut task, TaskStatus::Running).await?;
        } else {
            self.store_task(&mut task).await?;
        }
        let card = self
            .hand_off(
                &run,
                &mut task,
                crate::handoff::HandoffSpec {
                    kind,
                    left,
                    worker: &worker,
                    template: None,
                    reason,
                },
            )
            .await?;
        self.notify_dispatched(caller.id, &task, &card).await;
        let machine = crate::machine::current_async().await;
        let opening = brief::handover_with(&task, &card, &machine);
        // Handing the task over starts the new worker's run.
        let envelope = self.relay_envelope(caller.id, opening);
        crate::attempts::begin(&mut task, Some(worker.id), Some(envelope.id));
        self.store_task(&mut task).await?;
        self.send_in_background(worker.id, envelope);
        Ok(task_json(&task))
    }

    pub(crate) async fn task_cancel(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            keep_branch: bool,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(task.id).await?;
        if task.report.merged_sha.is_some() && !task.status.is_terminal() {
            return Err(CoreError::Conflict(
                "the task is already integrated; finish its acceptance".into(),
            ));
        }
        if task.status == TaskStatus::Cancelled {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if task.status == TaskStatus::Verifying {
            return Err(CoreError::Conflict(format!(
                "#{} is still being verified; wait for its checks (the result arrives as a message), then cancel it",
                task.key
            )));
        }
        if task.status.is_terminal() {
            return Err(CoreError::Conflict(format!("#{} has ended", task.key)));
        }
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            task.assignee,
            HandoffOutcome::Cancelled,
        );
        let released = self
            .release_agents_for(&mut task, Some(TaskStatus::Cancelled))
            .await;
        self.cleanup_worktree(&run, &task, !a.keep_branch, released.is_empty())
            .await;
        task.report.failure = Some(format!("cancelled by {}", caller.name));
        crate::attempts::close_open(
            &mut task,
            TaskRunOutcome::Cancelled,
            Some(format!("cancelled by {}", caller.name)),
        );
        self.transition(&mut task, TaskStatus::Cancelled).await?;
        self.schedule(&mut run).await?;
        Ok(json!({ "task": task_json(&task) }))
    }

    // -----------------------------------------------------------------------------------
    // Reporting (assignee)

    pub(crate) async fn task_progress(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            text: String,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_assignee(&task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(task.id).await?;
        Self::require_assignee(&task, caller)?;
        if task.status.is_terminal() {
            return Err(CoreError::Conflict(format!("#{} has ended", task.key)));
        }
        task.progress = Some(a.text.clone());
        // Reporting progress shows the worker is alive.
        if task.status == TaskStatus::Stalled {
            self.transition(&mut task, TaskStatus::Running).await?;
        } else {
            self.store_task(&mut task).await?;
        }
        self.publish(EventKind::TaskProgress {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            text: a.text.clone(),
        })
        .await;
        // The Planner's wake table: a progress note that addresses nobody wakes
        // the lead to evaluate it; one that addresses another teammate does not, and the lead's
        // own note never wakes it.
        self.wake_lead_on_progress(&run, &task, caller, &a.text)
            .await;
        Ok(json!({ "recorded": true }))
    }
}
