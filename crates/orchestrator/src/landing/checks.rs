use chrono::Utc;
use crossagents_core::exec::{Completion, ExecutionOutcome, NotStartedReason, RootExit, TreeDisposition};
use crossagents_core::{Agent, CheckResult, ChecksState, CoreError, LandMode, Run, RunDelivery, RunDeliveryState, RunId, RunVerification};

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
        checked_run.base_branch = self.round_base(run).await?.0;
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
        if !self.has_changes(run).await? {
            // Nothing to check, so nothing for a result to be about: an older result must not
            // stand for what is here now.
            return Ok(());
        }
        // What the checks are about, taken before they run: for a lead in the person's
        // directory that is the content, since there is no commit to bind them to.
        let snapshot = self.checks_snapshot_of(run, &dir).await;
        let commit = if snapshot.is_none() { self.clean_commit(run, &dir).await } else { None };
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
                    Vec::new(),
                    snapshot,
                    commit,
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
                    Vec::new(),
                    snapshot,
                    commit,
                )
                .await;
        }
        // The same commit passed these checks already (run_land checked it, and run_finish
        // comes after; or the lead called again with nothing changed): what they would say
        // is what they said, so they do not run again.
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
        self.record_checks(run.id, ChecksState::Ran, results.clone(), commands.clone(), snapshot, commit)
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
        expected: Vec<String>,
        snapshot: Option<String>,
        commit: Option<String>,
    ) -> Result<(), CoreError> {
        let _guard = self.lock(id).await;
        let mut stored = self.store.get_run(id).await?;
        stored.checks = results;
        stored.checks_expected = Some(expected);
        stored.checks_state = Some(state);
        stored.checks_snapshot = snapshot;
        stored.checks_commit = commit;
        stored.updated_at = Utc::now();
        self.store.update_run(&stored).await
    }

    /// A content fingerprint stands for the person's working directory or a dirty checkout.
    /// A clean integration checkout instead uses its exact commit.
    async fn checks_snapshot_of(&self, run: &Run, dir: &std::path::Path) -> Option<String> {
        if !run.versioned() {
            return None;
        }
        let person_dir = run.leads_in_place() && dir == self.integration_path(run).as_path();
        if !person_dir && self.clean_commit(run, dir).await.is_some() {
            return None;
        }
        match crate::inplace::snapshot(dir).await {
            Ok(snapshot) => Some(snapshot),
            Err(err) => {
                tracing::warn!(run = %run.id, error = %err, "cannot fingerprint the directory the checks ran on");
                None
            }
        }
    }

    /// Current version in this round's own checkout or, for a historical round, its branch.
    async fn current_run_version(&self, run: &Run) -> Option<String> {
        if !run.versioned() {
            return None;
        }
        if run.leads_in_place() && run.status.is_terminal() {
            return crate::inplace::snapshot(&run.repo).await.ok();
        }
        let ws = self.ws_for(run);
        let dir = self.inplace_checks_dir(run).await.unwrap_or_else(|| self.integration_path(run));
        if run.leads_in_place() || (dir.exists() && ws.current_branch(&dir).await.ok().as_deref() == Some(run.branch.as_str())) {
            if let Some(snapshot) = self.checks_snapshot_of(run, &dir).await {
                return Some(snapshot);
            }
            return self.clean_commit(run, &dir).await;
        }
        ws.branch_head(&run.repo, &run.branch).await.ok().filter(|head| !head.is_empty())
    }

    /// Recompute the current delivery observation from the actual branch/checkout or immutable landing receipt.
    /// A missing historical branch cannot supply evidence of a current version.
    pub async fn project_delivery(&self, run: &Run) -> RunDelivery {
        use RunDeliveryState::*;
        let target = if run.landed.is_some() {
            run.delivery.as_ref().and_then(|delivery| delivery.target.clone())
        } else {
            None
        };
        let target = match target {
            Some(target) => Some(target),
            None => self.round_base(run).await.ok().map(|(base, _)| base),
        };
        let (state, reference, version) = if let Some(landing) = &run.landed {
            let version = match landing.mode {
                LandMode::Merge | LandMode::Squash => {
                    let reference = landing.reference.as_str();
                    if matches!(reference.len(), 40 | 64) && reference.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        Some(reference.to_owned())
                    } else {
                        self.ws_for(run).resolve_commit(&run.repo, reference).await.ok()
                    }
                },
                LandMode::Pr => run.delivery.as_ref()
                    .filter(|delivery| delivery.state == PrOpened && delivery.reference.as_deref() == Some(landing.reference.as_str()))
                    .and_then(|delivery| delivery.version.clone()),
            };
            (landing.mode.delivery_state(), Some(landing.reference.clone()), version)
        } else if run.leads_in_place() {
            let version = self.current_run_version(run).await;
            match self.has_changes(run).await {
                Ok(false) if run.versioned() => (NoChanges, None, version),
                _ => (InPlace, Some(run.repo.display().to_string()), version),
            }
        } else {
            let version = self.current_run_version(run).await;
            match self.has_changes(run).await {
                Ok(true) => (Pending, Some(run.branch.clone()), version),
                Ok(false) => (NoChanges, None, version),
                Err(_) if run.delivery.as_ref().is_some_and(|d| d.state == NoChanges) => (NoChanges, None, None),
                Err(_) => (Unknown, None, None),
            }
        };
        let verification = Self::verification_for(run, version.as_deref());
        RunDelivery { state, reference, target, version, verification }
    }

    fn verification_for(run: &Run, version: Option<&str>) -> RunVerification {
        use RunVerification::*;
        if run.checks_state != Some(ChecksState::Ran) || run.checks.is_empty() {
            return Unverified;
        }
        let Some(checked) = run.checks_snapshot.as_deref().or(run.checks_commit.as_deref()) else {
            return Unverified;
        };
        if version != Some(checked) {
            return if version.is_some() { Stale } else { Unverified };
        }
        if run.checks_expected.as_ref().is_some_and(|commands| CheckResult::matches_commands(&run.checks, commands)) {
            Verified
        } else if run.checks.iter().any(|check| matches!(check.outcome,
            ExecutionOutcome::Started {
                root: RootExit::Exited { code },
                completion: Completion::Finished,
                tree: TreeDisposition::Empty | TreeDisposition::Terminated,
                ..
            } if code != 0)) {
            Failed
        } else {
            Unverified
        }
    }

    /// The lead must check the content which it is about to close. A person may end a
    /// round explicitly even if the current version is unverified or stale.
    pub(super) async fn require_checks_current(&self, run: &Run) -> Result<(), CoreError> {
        if run.landed.is_some() || !self.has_changes(run).await? {
            return Ok(());
        }
        let current = self.current_run_version(run).await;
        let checked = run.checks_snapshot.as_ref().or(run.checks_commit.as_ref());
        let same_version = current.as_ref().is_some_and(|current| Some(current) == checked);
        let settled = match run.checks_state {
            Some(ChecksState::NotConfigured | ChecksState::NotApplicable { .. }) => true,
            Some(ChecksState::Ran) => Self::verification_for(run, current.as_deref()) == RunVerification::Verified,
            None => false,
        };
        if same_version && settled {
            return Ok(());
        }
        Err(CoreError::Conflict("the run content changed or checks did not verify the current version; check again before closing".into()))
    }
}
