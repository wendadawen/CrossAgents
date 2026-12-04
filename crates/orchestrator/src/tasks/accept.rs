//! Issuer decisions on task results and branch synchronization.

use crossagents_core::{
    Agent, ClaimRole, CoreError, HandoffOutcome, TaskReport, TaskRunOutcome, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;
use crate::tools::args;

use super::task_json;

impl Orchestrator {
    // -----------------------------------------------------------------------------------
    // Deciding (issuer)

    /// Merges the task's verified commit into the run branch. A conflict leaves everything as
    /// it was and returns the conflicting hunks.
    ///
    /// The gate: a task being verified is refused, `force` or not. A
    /// plain accept needs every check to have passed and nothing to have changed since the
    /// checks; it merges the verified commit and nothing else. Failed or missing checks, a
    /// task with none, an interrupted verification, a stalled task and work done after the
    /// checks are accepted only with `force` and a `reason`, which is recorded.
    pub(crate) async fn task_accept(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            message: Option<String>,
            /// Accept although nothing verified it (or it changed since); `reason` is required
            /// and recorded.
            #[serde(default)]
            force: bool,
            #[serde(default)]
            reason: Option<String>,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(task.id).await?;
        if task.status == TaskStatus::Merged {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if task.status == TaskStatus::Verifying {
            return Err(CoreError::Conflict(format!(
                "#{} is still being verified; its checks' result arrives as a message, then accept it",
                task.key
            )));
        }
        if !matches!(task.status, TaskStatus::Passed | TaskStatus::Stalled) {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}; accept a task once it is reported done (or stalled with work you want)",
                task.key, task.status
            )));
        }
        let (base, into) = self.base_of(&run, &task).await?;
        let ws = self.ws_for(&run);
        let mut unchecked = Vec::new();
        let mut merged_sha = task.report.merged_sha.clone();
        if let Some(sha) = &merged_sha {
            // Recovery after persisting the merge but before finalizing the task.
            if task.report.merge_base.as_deref() != Some(base.as_str())
                || !self.verified_integration(&run, &base, sha).await?
            {
                return Err(CoreError::Conflict(
                    "the recorded merge is absent from the integration branch".into(),
                ));
            }
            if let Some(reason) = &task.report.forced {
                unchecked.push(format!("accepted with force: {reason}"));
            }
        } else {
            let dir = task.worktree.as_deref().filter(|path| path.exists());
            let verified = task
                .report
                .verified_sha
                .clone()
                .filter(|sha| !sha.is_empty());
            unchecked = self.unverified_reasons(&run, &task, &base, dir).await?.reasons;

            let reason = a
                .reason
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty());
            if !unchecked.is_empty() && (!a.force || reason.is_none()) {
                return Err(CoreError::Conflict(format!(
                    "#{} is not verified: {}. Accept it anyway with force: true and a reason, or send it back (task_rework), or have it verified again (task_verify).",
                    task.key,
                    unchecked.join("; ")
                )));
            }
            let message = a
                .message
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{}: {}", task.key, task.title));

            if let Some(dir) = dir {
                let target = if unchecked.is_empty() {
                    verified.clone().ok_or_else(|| {
                        CoreError::Conflict("the verification has no commit".into())
                    })?
                } else {
                    ws.commit_all(dir, &message).await?;
                    ws.head(dir).await?
                };
                if run.versioned() {
                    if target.is_empty() {
                        return Err(CoreError::Conflict(
                            "the task has no Git commit to integrate".into(),
                        ));
                    }
                    // Merge into the expected checkout, never whatever branch happens to be there.
                    if ws.current_branch(&into).await? != base {
                        return Err(CoreError::Conflict(
                            "the integration checkout is on another branch".into(),
                        ));
                    }
                    if base == run.branch {
                        self.commit_lead(&run, &format!("crossagents: {}", run.title))
                            .await?;
                    }
                    if let Err(err) = ws.merge(&into, &target, &message).await {
                        return Ok(json!({
                            "merged": false,
                            "conflict": err.to_string(),
                            "next": "Resolve it: task_rework (the worker can branch_sync and fix it) or task_drop.",
                        }));
                    }
                    if !ws.contains_commit(&run.repo, &base, &target).await? {
                        return Err(CoreError::Conflict(
                            "the integration branch does not contain the task commit".into(),
                        ));
                    }
                    merged_sha = Some(target);
                }
            } else {
                // A missing checkout alone proves nothing. Only a checked, approved target
                // actually present on the expected branch can recover a lost acceptance.
                let Some(target) = verified.filter(|_| unchecked.is_empty()) else {
                    return Err(CoreError::Conflict(
                        "the task checkout is missing and its integration cannot be proven".into(),
                    ));
                };
                if !self.verified_integration(&run, &base, &target).await? {
                    return Err(CoreError::Conflict("the task checkout is missing and its commit is absent from the integration branch".into()));
                }
                merged_sha = Some(target);
            }
            if !unchecked.is_empty() {
                task.report.forced = reason;
                task.progress = Some(format!(
                    "merged without a verification, at {}'s word: {}",
                    caller.name,
                    task.report.forced.as_deref().unwrap_or_default()
                ));
            }
            task.report.merged_sha = merged_sha.clone();
            task.report.merge_base = merged_sha.as_ref().map(|_| base.clone());
            // The Git fact must be durable before releasing agents or removing their checkout.
            self.store_task(&mut task).await?;
        }
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            task.assignee,
            HandoffOutcome::Delivered,
        );
        let released = self
            .release_agents_for(&mut task, Some(TaskStatus::Merged))
            .await;
        self.cleanup_worktree(&run, &task, true, released.is_empty())
            .await;
        task.report.failure = None;
        // Accepting a stalled task stands in for the report its worker never sent.
        if task.status == TaskStatus::Stalled {
            self.transition(&mut task, TaskStatus::Passed).await?;
        }
        // Before the merge is announced, so whoever reads the run on that event sees it.
        self.sync_resolved(&mut run, &task).await?;
        self.transition(&mut task, TaskStatus::Merged).await?;
        // The waiting-for-acceptance notice is done: it no longer wakes the lead.
        self.settle_accept_notice(
            task.issuer_or(run.planner),
            &task,
            &format!("#{} was accepted and merged.", task.key),
        )
        .await;
        // Where the workflow goes next: the step `spec.next` names is
        // released, or opened for the teammate it names, before the schedule pass starts it.
        let next = self.after_accept(&run, &task).await?;
        self.schedule(&mut run).await?;
        let verified_word = if unchecked.is_empty() {
            json!("verified")
        } else {
            json!("forced")
        };
        Ok(json!({
            "merged": true,
            "task": task_json(&task),
            "into": base,
            "as": verified_word,
            "merged_sha": merged_sha,
            "unverified": unchecked,
            "next_step": next.as_ref().map(crate::handoff::NextStep::json),
        }))
    }

    /// `task_accept` with `tasks`: each task is accepted on its own, with what a single accept
    /// takes, and each outcome comes back in `results`, so one refusal does not hide the others.
    pub(crate) async fn task_accept_all(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let Some(list) = input.get("tasks").cloned() else {
            return self.task_accept(caller, input).await;
        };
        let refs: Vec<String> = serde_json::from_value(list).map_err(|err| {
            CoreError::Conflict(format!("tasks must be a list of task keys or ids: {err}"))
        })?;
        if refs.is_empty() {
            return Err(CoreError::Conflict(
                "tasks is empty: name the tasks to accept".into(),
            ));
        }
        let mut results = Vec::new();
        for task in refs {
            let mut one = input.clone();
            if let Value::Object(fields) = &mut one {
                fields.remove("tasks");
                fields.insert("task".into(), json!(task));
            }
            match self.task_accept(caller, one).await {
                Ok(value) => results.push(json!({ "task": task, "result": value })),
                Err(err) => results.push(json!({ "task": task, "refused": err.to_string() })),
            }
        }
        Ok(json!({ "results": results }))
    }

    pub(crate) async fn task_rework(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            notes: String,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(task.id).await?;
        if task.report.merged_sha.is_some() {
            return Err(CoreError::Conflict(
                "the task is already integrated; finish its acceptance".into(),
            ));
        }
        if task.status == TaskStatus::Running {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if !matches!(
            task.status,
            TaskStatus::Passed | TaskStatus::Stalled | TaskStatus::Reviewing
        ) {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}",
                task.key, task.status
            )));
        }
        let Some(worker) = task.assignee else {
            return Err(CoreError::Conflict(format!(
                "#{} has no worker any more; task_assign it",
                task.key
            )));
        };
        // Work that keeps going back and forth stops here, before anything changes: the tool
        // says so and the lead has been told.
        if self.reject_stopped(&run, &task).await? {
            return Ok(json!({
                "task": task_json(&task),
                "stopped": format!(
                    "#{} has gone back as often as it may ({} times); it stays as it is. Change what is asked of it, or task_assign it elsewhere.",
                    task.key,
                    crate::handoff::MAX_BOUNCES
                ),
            }));
        }
        if task.reviewer.take().is_some() {
            let _ = self
                .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                .await;
        }
        // A new round: an older verification's report must not land on it.
        task.report.verification = None;
        crossagents_core::Handoff::end(&mut task.handoffs, Some(worker), HandoffOutcome::Reworked);
        task.attempts += 1;
        task.report.failure = None;
        task.report.rework.push(a.notes.trim().to_owned());
        self.transition(&mut task, TaskStatus::Running).await?;
        self.settle_accept_notice(
            task.issuer_or(run.planner),
            &task,
            &format!("#{} went back to its worker.", task.key),
        )
        .await;
        // Where it goes back to: `spec.on_reject` names a step or a teammate
        // whose fresh session takes it over; unset, or naming its own worker, it goes back to
        // its worker here, exactly as before.
        if let Some(name) = self
            .send_back(&run, &mut task, a.notes.trim(), "sent back for rework")
            .await?
        {
            return Ok(json!({ "task": task_json(&task), "sent_back_to": name }));
        }
        // The rework is the worker's next run.
        let envelope = self.relay_envelope(
            caller.id,
            format!(
                "{}\n\n---\nrework of task #{}\ntask_id: {}\nattempt: {}",
                a.notes.trim(),
                task.key,
                task.id,
                task.attempts
            ),
        );
        crate::attempts::begin(&mut task, Some(worker), Some(envelope.id));
        self.store_task(&mut task).await?;
        self.send_rework(&run, &task, worker, envelope, true).await;
        Ok(json!({ "task": task_json(&task) }))
    }

    /// Discards the task's result. With `requeue` the task starts over (fresh worktree,
    /// possibly another worker after task_assign); otherwise it is cancelled.
    pub(crate) async fn task_drop(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            requeue: bool,
            #[serde(default)]
            reason: Option<String>,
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
        if task.status.is_terminal() {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if task.status == TaskStatus::Verifying {
            return Err(CoreError::Conflict(format!(
                "#{} is still being verified; wait for its checks (the result arrives as a message), then drop it",
                task.key
            )));
        }
        // Its result is thrown away: that execution counts as cancelled.
        crossagents_core::Handoff::end(
            &mut task.handoffs,
            task.assignee,
            HandoffOutcome::Cancelled,
        );
        let released = self
            .release_agents_for(
                &mut task,
                Some(if a.requeue {
                    TaskStatus::Pending
                } else {
                    TaskStatus::Cancelled
                }),
            )
            .await;
        self.cleanup_worktree(&run, &task, true, released.is_empty())
            .await;
        task.worktree = None;
        task.branch = None;
        task.progress = None;
        task.report = TaskReport {
            failure: a.reason.clone(),
            // Requeue keeps the task ID, so a previously issued review attempt must never
            // become valid again even if a new checkout happens to have the same SHA.
            review_attempt: task.report.review_attempt,
            ..TaskReport::default()
        };
        let to = if a.requeue {
            TaskStatus::Pending
        } else {
            TaskStatus::Cancelled
        };
        crate::attempts::close_open(&mut task, TaskRunOutcome::Cancelled, a.reason.clone());
        self.transition(&mut task, to).await?;
        self.settle_accept_notice(
            task.issuer_or(run.planner),
            &task,
            &format!("#{} was dropped.", task.key),
        )
        .await;
        self.schedule(&mut run).await?;
        Ok(json!({ "task": task_json(&task) }))
    }

    /// Brings the run branch (what others merged since) into the task's worktree.
    pub(crate) async fn branch_sync(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let (run, task) = self.task_arg(caller, &input).await?;
        if task.assignee != Some(caller.id) {
            Self::require_issuer(&run, &task, caller)?;
        }
        let dir = Self::worktree(&task)?;
        self.ws_for(&run)
            .commit_all(&dir, &format!("{}: work in progress", task.key))
            .await?;
        let (base, _) = self.base_of(&run, &task).await?;
        match self
            .ws_for(&run)
            .merge(
                &dir,
                &base,
                &format!("crossagents: sync {} with {base}", task.key),
            )
            .await
        {
            Ok(()) => Ok(json!({ "synced": true, "from": base })),
            Err(err) => Ok(json!({ "synced": false, "conflict": err.to_string() })),
        }
    }
}
