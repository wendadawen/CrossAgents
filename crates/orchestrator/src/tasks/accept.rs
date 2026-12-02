use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, EventKind, HandoffOutcome, Run, SegmentPlan,
    SegmentSession, Task, TaskReport, TaskRunOutcome, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief;
use crate::engine::Orchestrator;
use crate::tools::args;
use crate::verify::all_passed;

use super::task_json;

pub(crate) struct OpenReview<'a> {
    pub(crate) template: AgentId,
    pub(crate) fresh: bool,
    pub(crate) restore: bool,
    pub(crate) focus: Option<&'a str>,
    pub(crate) from: AgentId,
}

impl Orchestrator {
    pub(crate) async fn review_request(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            reviewer: Option<String>,
            #[serde(default)]
            focus: Option<String>,
            /// `false`: the reviewer itself, with its conversation; unset, the task's plan
            /// decides for its own reviewer and a named one is a new segment too.
            #[serde(default)]
            fresh: Option<bool>,
            #[serde(default)]
            restore: bool,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let template = match &a.reviewer {
            // Any session may review: its role is how it was made, not what it may do
            // (whether it can take this one itself is checked below).
            Some(name) => self.agent_by_ref(name).await?.id,
            None => task
                .reviewer_template
                .or(run.config.reviewer)
                .ok_or_else(|| {
                    CoreError::Conflict("name a reviewer: this run has none by default".into())
                })?,
        };
        let fresh = a
            .fresh
            .unwrap_or(a.reviewer.is_some() || task.reviewer_fresh);
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(task.id).await?;
        if task.status == TaskStatus::Reviewing {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if task.status != TaskStatus::Passed {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}; reviews are for tasks reported done",
                task.key, task.status
            )));
        }
        let reviewer = self
            .open_review_locked(
                &run,
                &mut task,
                OpenReview {
                    template,
                    fresh,
                    restore: a.restore,
                    focus: a.focus.as_deref(),
                    from: caller.id,
                },
            )
            .await?;
        Ok(json!({ "task": task_json(&task), "reviewer": reviewer.name }))
    }

    /// Opens a review of `task` (passed) by `template`: a fresh session of it, or the template
    /// itself with its conversation. The verified commit and the round are recorded on the task
    /// (`reviewed_sha`, `review_attempt`), so the verdict can be bound to them; the brief carries
    /// them, and the last round's findings with the worker's answers. The caller holds the run's
    /// lock.
    pub(crate) async fn open_review_locked(
        &self,
        run: &Run,
        task: &mut Task,
        req: OpenReview<'_>,
    ) -> Result<Agent, CoreError> {
        let OpenReview {
            template,
            fresh,
            restore,
            focus,
            from,
        } = req;
        let cwd = Self::worktree(task)?;
        self.ws_for(run)
            .commit_all(&cwd, &format!("{}: {}", task.key, task.title))
            .await?;
        // The reviewer is a teammate too: it moves into the worktree for a segment of its
        // own (a new CLI session by default, or its own conversation), and goes home when
        // the task ends. Nobody is cloned for it.
        let me = self.store.get_agent(template).await?;
        let session = if fresh {
            SegmentSession::New
        } else {
            SegmentSession::Keep
        };
        self.take_self(
            run,
            task,
            &me,
            ClaimRole::Reviewer,
            restore,
            &SegmentPlan::new(session),
        )
        .await?;
        let reviewer = self.store.get_agent(template).await?;
        task.reviewer_session = None;
        // A review that waited for its reviewer is open: what it said while waiting is stale.
        task.progress = None;
        task.reviewer = Some(reviewer.id);
        self.publish(EventKind::TaskReviewer {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            reviewer: reviewer.id,
        })
        .await;
        task.report.reviewed_sha = task.report.verified_sha.clone();
        task.report.review_attempt += 1;
        task.report.review = None;
        task.report.verdict = None;
        self.transition(task, TaskStatus::Reviewing).await?;
        // A task that waited to be accepted is in review now: its notice no longer says so.
        self.settle_accept_notice(from, task, &format!("#{} is in review.", task.key))
            .await;
        let text = self.review_message(run, task, focus).await;
        self.relay(reviewer.id, from, text, None);
        Ok(reviewer)
    }

    /// The brief of a review round of `task`: the commit it reads (`reviewed_sha`),
    /// the round (`attempt`), the last round's findings with the worker's answers,
    /// and the task with its facts. Sent when the round opens, and again after a hub restart.
    pub(crate) async fn review_message(
        &self,
        run: &Run,
        task: &Task,
        focus: Option<&str>,
    ) -> String {
        let focus = focus
            .map(|f| format!("{}\n\n", f.trim()))
            .unwrap_or_default();
        let before = crate::review::previous_round(&task.report);
        let sha = task.report.reviewed_sha.clone().unwrap_or_default();
        format!(
            "{focus}Review branch {} against {} (your working directory has it checked out).\nreviewed_sha: {sha}\nattempt: {}\n\n{}{}\n\n{}",
            task.branch.as_deref().unwrap_or("?"),
            run.branch,
            task.report.review_attempt,
            brief::task(task),
            if before.is_empty() {
                String::new()
            } else {
                format!("\n\n{before}")
            },
            brief::facts(task)
        )
    }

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
        let dir = Self::worktree(&task)?;
        let (base, into) = self.base_of(&run, &task).await?;
        // What keeps this from being a plain accept: why, in the issuer's words.
        let mut unchecked: Vec<String> = Vec::new();
        if task.report.interrupted {
            unchecked.push("the hub restarted before its checks finished".into());
        }
        if task.spec.acceptance.is_empty() {
            unchecked.push("it has no checks (spec.acceptance is empty)".into());
        } else if task.report.checks.is_empty() {
            unchecked.push("its checks never ran".into());
        } else if !all_passed(&task.report.checks) {
            unchecked.push("its checks did not pass".into());
        }
        if task.status == TaskStatus::Stalled {
            unchecked.push("it is stalled: its worker never reported".into());
        }
        // A task that was reviewed is accepted plainly only on the verdict its review gave the very
        // commit it verified. A verdict on another commit, or one that is not a merge, takes force
        // and a reason. A task never reviewed is accepted as it always was.
        if task.report.review_attempt > 0 {
            let approved = task.report.verdict
                == Some(crossagents_core::model::ReviewVerdict::Merge)
                && task.report.reviewed_sha.is_some()
                && task.report.reviewed_sha == task.report.verified_sha;
            if !approved {
                unchecked.push("its review did not approve this commit".into());
            }
        }
        let verified = task
            .report
            .verified_sha
            .clone()
            .filter(|_| !task.report.interrupted);
        match (&verified, dir.exists()) {
            (None, _) => {
                if task.status == TaskStatus::Passed {
                    unchecked.push("nothing verified its report".into());
                }
            }
            (Some(_), true) => {
                let head = self.ws_for(&run).head(&dir).await.ok();
                if let Some(verified) = &verified
                    && head.as_deref().map(str::trim) != Some(verified.trim())
                {
                    unchecked.push("it changed after its checks".into());
                }
                let dirty = self
                    .ws_for(&run)
                    .uncommitted(&dir)
                    .await
                    .unwrap_or_default();
                if !dirty.is_empty() {
                    unchecked.push(format!(
                        "it has uncommitted changes since its checks: {}",
                        dirty.join(", ")
                    ));
                }
            }
            (Some(_), false) => {}
        }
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
        // What this accept stands on: the verified commit, else what the worker left now.
        let merge_target = match (&verified, unchecked.is_empty()) {
            (Some(sha), true) => Some(sha.clone()),
            _ => None,
        };
        // What was actually merged, for the answer: the verified commit, or (forced) the
        // commit that holds what is in the worktree now. Never the verified one for a forced
        // merge: that would name a commit the run branch does not have.
        let mut merged_sha = merge_target.clone();
        // No worktree left: an earlier accept merged it and cleaned up, then failed before
        // recording that; this one only records it.
        if dir.exists() {
            // The issuer's, written to the project's rules; the hub cannot read those.
            let message = a
                .message
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{}: {}", task.key, task.title));
            let target = match merge_target {
                Some(sha) => sha,
                None => {
                    // Forced: what is there now, never checked as it is.
                    self.ws_for(&run).commit_all(&dir, &message).await?;
                    merged_sha = self.ws_for(&run).head(&dir).await.ok();
                    task.branch.clone().unwrap_or_default()
                }
            };
            if base == run.branch {
                // The lead's own edits in the run's checkout would block the merge.
                self.commit_lead(&run, &format!("crossagents: {}", run.title))
                    .await?;
            }
            if let Err(err) = self.ws_for(&run).merge(&into, &target, &message).await {
                return Ok(json!({
                    "merged": false,
                    "conflict": err.to_string(),
                    "next": "Resolve it: task_rework (the worker can branch_sync and fix it) or task_drop.",
                }));
            }
        }
        if let Some(reason) = &reason
            && !unchecked.is_empty()
        {
            task.report.forced = Some(reason.clone());
            task.progress = Some(format!(
                "merged without a verification, at {}'s word: {reason}",
                caller.name
            ));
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
