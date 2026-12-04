use chrono::Utc;
use crossagents_core::exec::{Completion, ExecutionOutcome, NotStartedReason, TreeDisposition};
use crossagents_core::{Agent, CheckResult, ChecksState, CoreError, Run, RunId};

use crate::engine::Orchestrator;
use crate::{brief, project};

use super::passed_on;

impl Orchestrator {
    /// The run the caller leads and is still open.
    pub(super) async fn led_run(&self, caller: &Agent) -> Result<Run, CoreError> {
        match self.run_of(caller.id).await? {
            Some((run, _)) if run.planner == caller.id => Ok(run),
            _ => Err(CoreError::Conflict("you lead no run".into())),
        }
    }

    /// The project's run checks (`crossagents.toml`) in the run's checkout, before the lead
    /// lands or finishes a run that changed something. The results
    /// stay on the run; a failure refuses `tool` with the output, for the lead to fix. The
    /// person is not held to them: they land or end the run from the run page.
    pub(super) async fn require_run_checks(&self, run: &Run, tool: &str) -> Result<(), CoreError> {
        let mut checked_run = run.clone();
        if tool == "run_land" {
            checked_run.base_branch = self.round_base(run).await?.0;
        }
        let run = &checked_run;
        // Where the workers' results are, when there are any: checks about a run whose lead
        // works in the person's directory are about the integration workspace it gathered
        // them in, not the directory the results have not reached yet.
        let dir = self
            .inplace_checks_dir(run)
            .await
            .unwrap_or_else(|| self.integration_path(run));
        if run.landed.is_some() || !tokio::fs::try_exists(&dir).await.unwrap_or(false) {
            return Ok(());
        }
        let tasks = self.store.list_tasks(run.id).await?;
        if !self.has_changes(run, &tasks).await? {
            // Nothing to check, so nothing for a result to be about: an older result must not
            // stand for what is here now.
            return self.bound_checks_to(run.id, None).await;
        }
        // What the checks are about, taken before they run: for a lead in the person's
        // directory that is the content, since there is no commit to bind them to.
        let snapshot = self.checks_snapshot_of(run).await;
        let check_dir = dir.clone();
        let checks = tokio::task::spawn_blocking(move || project::run_checks(&check_dir))
            .await
            .map_err(|e| CoreError::Storage(format!("run checks task failed: {e}")))?
            .map_err(|e| CoreError::Conflict(format!("{e}; fix it, then call {tool} again")))?;
        // Not checked is said as such, never left to read as passed.
        if checks.checks.is_empty() {
            return self
                .record_checks(
                    run.id,
                    ChecksState::NotConfigured,
                    Vec::new(),
                    snapshot,
                    None,
                )
                .await;
        }
        // What the run changes against its base, so that a check scoped to other paths is
        // skipped. Not knowing (an error) runs them all.
        let listed = self
            .ws_for(run)
            .changed_files(&dir, &run.base_branch)
            .await
            .inspect_err(|err| {
                tracing::warn!(run = %run.id, error = %err, "cannot list the run's changes; running every check");
            })
            .ok();
        let changed = listed.clone().unwrap_or_default();
        let commands = checks.commands_for(&changed);
        if commands.is_empty() {
            let declared = u32::try_from(checks.checks.len()).unwrap_or(u32::MAX);
            return self
                .record_checks(
                    run.id,
                    ChecksState::NotApplicable { declared },
                    Vec::new(),
                    snapshot,
                    None,
                )
                .await;
        }
        // The same commit passed these checks already (run_land checked it, and run_finish
        // comes after; or the lead called again with nothing changed): what they would say
        // is what they said, so they do not run again.
        let commit = if snapshot.is_none() {
            self.clean_commit(run, &dir).await
        } else {
            None
        };
        if let Some(commit) = commit.as_deref()
            && passed_on(run, commit, &commands)
        {
            tracing::info!(run = %run.id, commit, "the checks passed on this commit already; not running them again");
            return Ok(());
        }
        let env = project::check_env(
            project::CheckLevel::Land,
            &run.base_branch,
            listed.as_deref(),
        );
        let results = self
            .verifier
            .check_with(&dir, &commands, checks.timeout, &env)
            .await;
        self.record_checks(run.id, ChecksState::Ran, results.clone(), snapshot, commit)
            .await?;
        if CheckResult::matches_commands(&results, &commands) {
            return Ok(());
        }
        let Some(bad) = results.iter().find(|r| !r.passed()) else {
            return Err(CoreError::Conflict(format!(
                "the project's configured checks returned incomplete execution results; run {tool} again"
            )));
        };
        // The checks hold the checkout's build directory; when it did
        // not come free in time nothing ran, and that says nothing about the change.
        if matches!(
            bad.outcome,
            ExecutionOutcome::NotStarted {
                reason: NotStartedReason::LockTimeout,
                ..
            }
        ) {
            return Err(CoreError::Conflict(format!(
                "the project's checks ({}) did not run: {}\nThe checks wait for whatever \
                 builds in this checkout; this is not a problem in your change: call {tool} \
                 again when it is free.",
                project::FILE,
                bad.output
            )));
        }
        if matches!(bad.outcome, ExecutionOutcome::NotStarted { .. }) {
            return Err(CoreError::Conflict(format!(
                "the project's checks ({}) did not start: {}\nResolve the execution problem and call {tool} again.",
                project::FILE,
                brief::checks(&results)
            )));
        }
        let incomplete = match bad.outcome {
            ExecutionOutcome::Started {
                completion: Completion::TimedOut { .. },
                ..
            } => Some("timed out"),
            ExecutionOutcome::Started {
                completion: Completion::Cancelled { .. },
                ..
            } => Some("were cancelled"),
            ExecutionOutcome::Started {
                tree: TreeDisposition::Unknown | TreeDisposition::Inherited,
                ..
            } => Some("have unconfirmed process-tree cleanup"),
            ExecutionOutcome::Unknown { .. }
            | ExecutionOutcome::Started {
                completion: Completion::Unknown { .. },
                ..
            } => Some("have an unknown execution result"),
            _ => None,
        };
        if let Some(reason) = incomplete {
            return Err(CoreError::Conflict(format!(
                "the project's checks ({}) {reason}: {}\nResolve the execution problem and call {tool} again.",
                project::FILE,
                brief::checks(&results)
            )));
        }
        // Output can suggest a diagnosis, but cannot establish the failure's cause.
        let hint = if crate::running::in_use_failure(&bad.output) {
            "\nThe output suggests a file may be in use. Check for concurrent builds or tests."
        } else {
            ""
        };
        Err(CoreError::Conflict(format!(
            "the project's checks ({}) failed: {}\nFix it in your checkout and call {tool} \
             again. If a check itself is wrong, tell the person: they can still land or end the \
             run from the run page.{hint}",
            project::FILE,
            brief::checks(&results)
        )))
    }

    /// The commit `dir` is at when nothing in it is uncommitted: then the commit stands for
    /// what the checks see. `None` when something is uncommitted or it cannot be told.
    async fn clean_commit(&self, run: &Run, dir: &std::path::Path) -> Option<String> {
        if !run.versioned() {
            return None;
        }
        let ws = self.ws_for(run);
        if !ws.uncommitted(dir).await.ok()?.is_empty() {
            return None;
        }
        ws.head(dir)
            .await
            .ok()
            .filter(|head| !head.trim().is_empty())
    }

    /// Keeps on the run how its checks went, and what content they were about (`snapshot`,
    /// for a lead in the person's own directory; `commit`, for a checkout with commits).
    async fn record_checks(
        &self,
        id: RunId,
        state: ChecksState,
        results: Vec<CheckResult>,
        snapshot: Option<String>,
        commit: Option<String>,
    ) -> Result<(), CoreError> {
        let _guard = self.lock(id).await;
        let mut stored = self.store.get_run(id).await?;
        stored.checks = results;
        stored.checks_state = Some(state);
        stored.checks_snapshot = snapshot;
        stored.checks_commit = commit;
        stored.updated_at = Utc::now();
        self.store.update_run(&stored).await
    }

    /// Unbinds the checks on record: nothing they found is about what is there now.
    async fn bound_checks_to(&self, id: RunId, snapshot: Option<String>) -> Result<(), CoreError> {
        let _guard = self.lock(id).await;
        let mut stored = self.store.get_run(id).await?;
        if stored.checks_snapshot == snapshot {
            return Ok(());
        }
        stored.checks_snapshot = snapshot;
        stored.updated_at = Utc::now();
        self.store.update_run(&stored).await
    }

    /// What a run's checks are about: the content of the person's directory for a lead that
    /// works there, since no commit stands for it. `None` when a commit does (a checkout of
    /// the run's own), when the directory is not versioned (nothing binds a result), or when
    /// the content cannot be read (said, not turned into a pass).
    async fn checks_snapshot_of(&self, run: &Run) -> Option<String> {
        if !(run.leads_in_place() && run.versioned()) {
            return None;
        }
        // With an integration workspace the checks ran on a commit there, which binds them
        // as any checkout does; only checks run in the person's directory need a content
        // fingerprint.
        if self.inplace_checks_dir(run).await.is_some() {
            return None;
        }
        let dir = self.integration_path(run);
        match crate::inplace::snapshot(&dir).await {
            Ok(snapshot) => Some(snapshot),
            Err(err) => {
                tracing::warn!(run = %run.id, error = %err, "cannot fingerprint the directory the checks ran on");
                None
            }
        }
    }

    /// Refuses to close a run whose lead works in the person's directory when the content
    /// moved since its checks ran: the result on record is about other content, so it counts
    /// neither as passed nor as failed — the checks run again.
    pub(super) async fn require_checks_current(&self, run: &Run) -> Result<(), CoreError> {
        if !(run.leads_in_place() && run.versioned()) || run.checks_state != Some(ChecksState::Ran)
        {
            return Ok(());
        }
        let Some(recorded) = run.checks_snapshot.as_deref() else {
            return Ok(());
        };
        let dir = self.integration_path(run);
        let now = crate::inplace::snapshot(&dir).await?;
        if now == recorded {
            return Ok(());
        }
        Err(CoreError::Conflict(format!(
            "the content of {} changed after the checks ran, so their result is about other \
             content and counts neither way. Run them again (run_finish does) and then close the \
             run",
            dir.display()
        )))
    }
}
