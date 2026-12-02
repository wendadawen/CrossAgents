use std::sync::Arc;
use std::time::Instant;

use crossagents_core::{
    Agent, AgentId, CoreError, EventKind, FindingAnswer, Run, Task, TaskId, TaskRunOutcome,
    TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief;
use crate::engine::Orchestrator;
use crate::plan;
use crate::tools::args;
use crate::verify::all_passed;

use super::{Recheck, merge_recheck, task_json};

impl Orchestrator {
    /// The assignee says it is done: the task goes into `Verifying` (a fresh verification id
    /// on it) and the hub commits, runs any checks, records the verified commit and only then
    /// makes it `Passed` and relays the worker's summary. Nothing the issuer sees as done has
    /// been unchecked.
    ///
    /// A task already `Passed` and not yet accepted can be reported again: the worker kept
    /// working, so the new report is a new round, checked like the first one. Only a call
    /// that brings nothing new - the same summary and nothing changed in the worktree since
    /// the verified commit, uncommitted work included - is the retried call it looks like.
    pub(crate) async fn complete_with_result(
        self: &Arc<Self>,
        caller: &Agent,
        id: TaskId,
        summary: String,
        result: Option<Value>,
        answers: Vec<FindingAnswer>,
    ) -> Result<(), CoreError> {
        let (run, _) = self.task_of(id).await?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(id).await?;
        Self::require_assignee(&task, caller)?;
        // Each answer names one finding of the last review; the hub refuses what it cannot place
        // before anything changes.
        for answer in &answers {
            if !task.report.findings.iter().any(|f| f.id == answer.id) {
                let known: Vec<&str> = task.report.findings.iter().map(|f| f.id.as_str()).collect();
                return Err(CoreError::Conflict(if known.is_empty() {
                    format!(
                        "#{} has no findings to answer; answers is for a review's findings",
                        task.key
                    )
                } else {
                    format!(
                        "answers: {:?} is not a finding of #{} (its findings are {})",
                        answer.id,
                        task.key,
                        known.join(", ")
                    )
                }));
            }
        }
        if let Some(schema) = &task.spec.result_schema {
            let value = result
                .as_ref()
                .ok_or_else(|| CoreError::Conflict("result is required by result_schema".into()))?;
            let validator = jsonschema::validator_for(schema)
                .map_err(|err| CoreError::Conflict(format!("invalid result_schema: {err}")))?;
            if let Err(err) = validator.validate(value) {
                return Err(CoreError::Conflict(format!(
                    "result at {}: {err}",
                    err.instance_path
                )));
            }
        }
        if task.status == TaskStatus::Verifying {
            return Ok(()); // a retried call: its checks are still running
        }
        if task.status == TaskStatus::Passed {
            if task.report.result == result && !self.brings_new_work(&run, &task, &summary).await {
                tracing::debug!(task = %task.key, "the same report again; the one it has stands");
                return Ok(());
            }
            // What the previous report said about the work no longer holds: the checks, the
            // commit they ran on and the diff they saw are about the work before this.
            task.report.checks.clear();
            task.report.diff_stat = None;
            task.report.verified_sha = None;
            task.report.unchecked = false;
        } else if !matches!(task.status, TaskStatus::Running | TaskStatus::Stalled) {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}; only a task being worked on can be completed",
                task.key, task.status
            )));
        }
        task.report.summary = Some(summary);
        task.report.result = result;
        task.report.answers = answers;
        task.report.failure = None;
        task.report.forced = None;
        task.report.interrupted = false;
        // The run ends here, with a report; the task does not.
        crate::attempts::close(&mut task, TaskRunOutcome::Reported, None, false);
        let token = uuid::Uuid::new_v4().to_string();
        task.report.verification = Some(token.clone());
        self.transition(&mut task, TaskStatus::Verifying).await?;
        // A waiting task reported again: what the lead was asked to accept is being checked again.
        self.settle_accept_notice(
            task.issuer_or(run.planner),
            &task,
            &format!("#{} reported again and is being checked.", task.key),
        )
        .await;
        let this = self.clone();
        let worker = caller.id;
        tokio::spawn(async move { this.report_done(id, worker, token, None).await });
        Ok(())
    }

    /// Whether a report on a `Passed` task carries work its checks did not see: a summary
    /// that is new, a worktree with an uncommitted change or a commit after the verified one,
    /// or nothing verified at all (the checks could not run). Only when all of that says no
    /// is the report the same one again.
    async fn brings_new_work(&self, run: &Run, task: &Task, summary: &str) -> bool {
        if task.report.summary.as_deref().map(str::trim) != Some(summary.trim()) {
            return true;
        }
        let Some(dir) = task.worktree.as_deref().filter(|dir| dir.exists()) else {
            // No worktree to have worked in: nothing can have changed.
            return false;
        };
        let ws = self.ws_for(run);
        if !ws.uncommitted(dir).await.unwrap_or_default().is_empty() {
            return true;
        }
        let Some(verified) = task
            .report
            .verified_sha
            .as_deref()
            .map(str::trim)
            .filter(|sha| !sha.is_empty())
        else {
            // Nothing verified what it stands on: report again to have it checked.
            return true;
        };
        match ws.head(dir).await {
            Ok(head) => head.trim() != verified,
            // Cannot tell what is there: let the checks run again rather than drop it.
            Err(_) => true,
        }
    }

    /// Commits, checks and records the report of `worker`, for the verification `token` only:
    /// a rework or a newer verification in the meantime drops this one instead of overwriting
    /// it. The order matters: `Passed` and the summary reach the issuer after the checks, so
    /// accepting on that word accepts checked work.
    ///
    /// Whatever goes wrong on the way - the commit, a worktree that is gone, the base branch,
    /// the checks' own bookkeeping - the task still leaves `Verifying`: the error is written
    /// into its report as the failure and the report goes to its issuer as an unverified one.
    /// A verification that never lands would leave the task stuck, refused to accept, rework
    /// or drop at once.
    async fn report_done(
        self: &Arc<Self>,
        id: TaskId,
        worker: AgentId,
        token: String,
        recheck: Option<Recheck>,
    ) {
        if let Err(err) = self.verify_and_record(id, worker, &token, recheck).await {
            self.record_verification_error(id, worker, &token, err)
                .await;
        }
    }

    /// The work of [`Self::report_done`]: everything that can fail.
    async fn verify_and_record(
        &self,
        id: TaskId,
        worker: AgentId,
        token: &str,
        recheck: Option<Recheck>,
    ) -> Result<(), CoreError> {
        let task = self.store.get_task(id).await?;
        let run = self.store.get_run(task.run_id).await?;
        if !Self::still_verifying(&task, token) {
            tracing::debug!(task = %task.key, "the report is for a verification that ended; dropping it");
            return Ok(());
        }
        let dir = Self::worktree(&task)?;
        let committed = self
            .ws_for(&run)
            .commit_all(&dir, &format!("{}: {}", task.key, task.title))
            .await?;
        let sha = self.ws_for(&run).head(&dir).await.ok();
        let (base, _) = self.base_of(&run, &task).await?;
        let diff_stat = self.ws_for(&run).diff_stat(&dir, &base).await.ok();
        let plan = self.task_checks(&run, &task, &dir, &base).await;
        let unchecked = plan.declared.is_empty();
        let started = std::time::Instant::now();
        let commands = match &recheck {
            Some(recheck) => recheck.commands.clone(),
            None => plan.declared.clone(),
        };
        // The same commit passed every one of these already (a report again with nothing
        // changed since): what they would say is what they said.
        let reused = match (&recheck, &sha, &task.report.passed_on) {
            (None, Some(sha), Some(passed)) if !unchecked && !committed && &passed.sha == sha => {
                commands
                    .iter()
                    .map(|c| passed.checks.iter().find(|r| &r.command == c && r.passed).cloned())
                    .collect::<Option<Vec<_>>>()
            }
            _ => None,
        };
        let rerun = if unchecked {
            Vec::new()
        } else if let Some(reused) = reused {
            tracing::info!(task = %task.key, "the checks passed on this commit already; not running them again");
            reused
        } else {
            self.verifier
                .check_with(&dir, &commands, plan.timeout, &plan.env)
                .await
        };
        let checks = match &recheck {
            Some(recheck) => merge_recheck(&plan.declared, &recheck.previous, &rerun),
            None => rerun.clone(),
        };
        let check_ms = started.elapsed().as_millis() as u64;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(id).await?;
        if !Self::still_verifying(&task, token) {
            tracing::debug!(task = %task.key, "the report is for a verification that ended; dropping it");
            return Ok(());
        }
        task.report.diff_stat = diff_stat;
        task.report.checks = checks.clone();
        if let Some(sha) = sha.clone()
            && all_passed(&checks)
            && checks.len() == plan.declared.len()
        {
            task.report.passed_on = Some(crossagents_core::PassedChecks {
                sha,
                checks: checks.clone(),
            });
        }
        task.report.verified_sha = sha;
        task.report.unchecked = unchecked;
        task.report.verification = None;
        self.transition(&mut task, TaskStatus::Passed).await?;
        if !checks.is_empty() {
            self.publish(EventKind::TaskCheckTimed {
                run_id: run.id,
                id,
                key: task.key.clone(),
                duration_ms: check_ms,
            })
            .await;
            self.publish(EventKind::TaskChecked {
                run_id: run.id,
                id,
                key: task.key.clone(),
                passed: all_passed(&checks),
                checks,
            })
            .await;
        }
        // The lead is not handed the report: what the verified report sets going decides
        // (review.rs, `after_verified`).
        self.after_verified(&run, &mut task, worker).await;
        Ok(())
    }

    /// A verification that failed on the way: the task is `Passed` at once, with the error as
    /// its failure and no verified commit, so a plain accept refuses it and its issuer can
    /// still rework, drop or verify it again. Nothing is written if the round is gone (a
    /// rework, a newer verification, a cancelled run).
    async fn record_verification_error(
        &self,
        id: TaskId,
        worker: AgentId,
        token: &str,
        err: CoreError,
    ) {
        let run_id = match self.store.get_task(id).await {
            Ok(task) => task.run_id,
            Err(_) => return,
        };
        let _guard = self.lock(run_id).await;
        let mut task = match self.store.get_task(id).await {
            Ok(task) => task,
            Err(_) => return,
        };
        if !Self::still_verifying(&task, token) {
            tracing::debug!(task = %task.key, error = %err, "a verification failed after its round ended; dropping the error");
            return;
        }
        let why = err.to_string();
        task.report.verification = None;
        task.report.verified_sha = None;
        task.report.unchecked = task.spec.acceptance.is_empty();
        task.report.failure = Some(format!("its verification could not run: {why}"));
        if let Err(err) = self.transition(&mut task, TaskStatus::Passed).await {
            tracing::error!(task = %task.key, error = %err, "cannot pass a task whose verification failed");
            return;
        }
        tracing::warn!(task = %task.key, error = %why, "a verification failed; the report waits as unverified");
        let Ok(run) = self.store.get_run(run_id).await else {
            return;
        };
        let _ = worker;
        self.notice(
            task.issuer_or(run.planner),
            &format!("task:{}:decide", task.id),
            &format!(
                "#{} is reported done, but nothing verified it: {why}. Decide: accept it with force and a reason, verify it again (task_verify), rework it (task_rework) or drop it (task_drop).",
                task.key
            ),
            crossagents_core::NoticeClass::Decide,
        )
        .await;
    }

    /// Whether `task` still waits for the verification `token` (nothing else wrote it).
    fn still_verifying(task: &Task, token: &str) -> bool {
        task.status == TaskStatus::Verifying && task.report.verification.as_deref() == Some(token)
    }

    /// Runs a task's checks again, or for the first time after the hub restarted before they
    /// finished (`interrupted`): a fresh verification id, so an older report cannot land on
    /// it. With `only_failed`, only the commands that failed or timed out last time run again;
    /// the results that passed are kept. Its issuer only; the result arrives as a message.
    pub(crate) async fn task_verify(
        self: &Arc<Self>,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            only_failed: bool,
        }
        let a: A = args(input.clone())?;
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(task.id).await?;
        if task.status == TaskStatus::Verifying {
            return Ok(json!({
                "task": task_json(&task),
                "next": "Its checks are already running; the result arrives as a message.",
            }));
        }
        if task.status != TaskStatus::Passed {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}; only a task whose report is ready can be verified again",
                task.key, task.status
            )));
        }
        Self::worktree(&task)?;
        let recheck = if a.only_failed {
            let failed: Vec<String> = task
                .report
                .checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| c.command.clone())
                .collect();
            if failed.is_empty() {
                return Err(CoreError::Conflict(format!(
                    "#{} has no failed checks to rerun (none failed, or none ran); call task_verify without only_failed to run them all",
                    task.key
                )));
            }
            Some(Recheck {
                commands: failed,
                previous: task.report.checks.clone(),
            })
        } else {
            None
        };
        task.report.interrupted = false;
        task.report.forced = None;
        task.report.checks.clear();
        // Asked to check again: run them, whatever passed on this commit before.
        task.report.passed_on = None;
        let token = uuid::Uuid::new_v4().to_string();
        task.report.verification = Some(token.clone());
        self.transition(&mut task, TaskStatus::Verifying).await?;
        let this = self.clone();
        let worker = task.assignee.unwrap_or(run.planner);
        let id = task.id;
        tokio::spawn(async move { this.report_done(id, worker, token, recheck).await });
        let next = if a.only_failed {
            "End your turn; the failed checks run again (the ones that passed are kept) and the result arrives as a message."
        } else {
            "End your turn; the checks' result arrives as a message."
        };
        Ok(json!({
            "status": "verifying",
            "next": next,
        }))
    }

    /// The assignee cannot finish: the task stalls and its issuer reads why, 
    pub(crate) async fn give_up(
        &self,
        caller: &Agent,
        id: TaskId,
        reason: String,
    ) -> Result<(), CoreError> {
        let (run, _) = self.task_of(id).await?;
        let _guard = self.lock(run.id).await;
        let mut task = self.store.get_task(id).await?;
        Self::require_assignee(&task, caller)?;
        if task.status.is_terminal() {
            return Err(CoreError::Conflict(format!("#{} has ended", task.key)));
        }
        task.report.failure = Some(reason.clone());
        crate::attempts::close(
            &mut task,
            TaskRunOutcome::GaveUp,
            Some(reason.clone()),
            false,
        );
        if task.status != TaskStatus::Stalled {
            self.transition(&mut task, TaskStatus::Stalled).await?;
        } else {
            self.store_task(&mut task).await?;
        }
        self.relay(
            task.issuer_or(run.planner),
            caller.id,
            format!(
                "I cannot finish this: {}\n\n{}",
                reason.trim(),
                brief::facts(&task)
            ),
            None,
        );
        Ok(())
    }

}
