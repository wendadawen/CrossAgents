//! The task tools: the issuer creates, checks, accepts, reworks
//! and drops tasks; the assignee reports; a reviewer gives a verdict. The hub carries out
//! each decision and relays what each side wrote — it decides nothing itself.

mod accept;
mod completion;
mod lifecycle;
mod questions;
#[cfg(test)]
mod tests;

pub(crate) use accept::OpenReview;

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use crossagents_core::{Agent, CheckResult, CoreError, Run, Task, TaskId, TaskReport, TaskStatus};
use crossagents_core::model::TaskVerification;
use serde_json::{Value, json};

use crate::engine::Orchestrator;

/// Largest diff or file text a tool returns.
pub(super) const READ_LIMIT: usize = 60 * 1024;
/// `workspace_run`: default and longest time limit.
pub(super) const RUN_DEFAULT: Duration = Duration::from_secs(300);
pub(super) const RUN_MAX: Duration = Duration::from_secs(1800);

pub(super) fn clip(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n… (cut; narrow it with paths or a line range)");
    }
    text
}

/// Whether the report's checks all passed: `None` before any ran (nothing to say about it).
/// `Passed` only says the report is ready, so this is how a failed verification shows.
pub(super) fn checks_ok(report: &TaskReport) -> Option<bool> {
    if report.checks.is_empty() {
        None
    } else {
        Some(report.checks.iter().all(|c| c.passed()))
    }
}

/// A verification that reruns only some of the checks (`task_verify` with `only_failed`): the
/// commands that failed or timed out last time, and every result from that round (the passing
/// ones stand; a failure the rerun cannot reach keeps its old result).
pub(super) struct Recheck {
    pub(super) commands: Vec<String>,
    pub(super) previous: Vec<crossagents_core::CheckResult>,
}

/// The full check list after a rerun of only some commands: each command in `acceptance` takes
/// the new result when it was rerun, else the one it had last time. A command the rerun never
/// reached (an earlier check failed and the group stops there) keeps its old failure.
pub(super) fn merge_recheck(
    acceptance: &[String],
    previous: &[crossagents_core::CheckResult],
    rerun: &[crossagents_core::CheckResult],
) -> Vec<crossagents_core::CheckResult> {
    acceptance
        .iter()
        .filter_map(|command| {
            rerun
                .iter()
                .find(|c| &c.command == command)
                .or_else(|| previous.iter().find(|c| &c.command == command))
                .cloned()
        })
        .collect()
}

/// What a task's verification runs, and how.
pub(super) struct TaskChecks {
    /// The task's acceptance commands, then the project's checks declared for every task
    /// (`level = "task"` in `crossagents.toml`) that its changes call for.
    declared: Vec<String>,
    timeout: Duration,
    /// What the commands are told about the change (`project::check_env`).
    env: Vec<(String, String)>,
}

#[derive(Default)]
pub(super) struct VerificationProblems {
    pub(super) reasons: Vec<String>,
    stale: bool,
}

impl VerificationProblems {
    fn stale(&mut self, reason: String) {
        self.stale = true;
        self.reasons.push(reason);
    }
}

impl Orchestrator {
    /// Collect why the current contract has no plain-accept evidence.
    pub(super) async fn unverified_reasons(
        &self,
        run: &Run,
        task: &Task,
        base: &str,
        dir: Option<&Path>,
    ) -> Result<VerificationProblems, CoreError> {
        let verified = task
            .report
            .verified_sha
            .clone()
            .filter(|sha| !sha.is_empty());
        let ws = self.ws_for(run);
        let mut unchecked = VerificationProblems::default();
        let reviewer = task.reviewer_template.or(run.config.reviewer);
        if task.report.interrupted {
            unchecked.reasons.push("the hub restarted before its checks finished".into());
        }
        if task.report.failure.is_some() {
            unchecked.reasons.push("its verification is incomplete or failed".into());
        }
        if task.status == TaskStatus::Stalled {
            unchecked.reasons.push("it is stalled: its worker never reported".into());
        }
        if task.spec.acceptance.is_empty() {
            unchecked.reasons.push("it has no checks (spec.acceptance is empty)".into());
        }
        let receipt_current = verified
            .as_deref()
            .is_some_and(|sha| task.receipt_matches(sha, reviewer));
        if !receipt_current {
            unchecked.stale("its verification receipt is missing or stale".into());
        }
        if !task.report.receipt.as_ref().is_some_and(|receipt| {
            CheckResult::matches_commands(&task.report.checks, &receipt.commands)
        }) {
            unchecked.reasons.push("its checks did not all run and pass".into());
        }
        if reviewer.is_some() || task.report.review_attempt > 0 {
            let approved = task.report.verdict
                == Some(crossagents_core::model::ReviewVerdict::Merge)
                && task.report.reviewed_sha.is_some()
                && task.report.reviewed_sha == verified
                && crate::workspace::ReviewWorkspace::issued(&self.review_root(run), run, task)
                    .is_ok()
                && receipt_current;
            if !approved {
                unchecked.reasons.push("its review did not approve this commit".into());
            }
        }
        if let Some(dir) = dir
            && let Some(sha) = &verified
        {
            if ws.head(dir).await?.as_str() != sha.as_str() {
                unchecked.stale("it changed after its checks".into());
            }
            let dirty = ws.uncommitted(dir).await?;
            if !dirty.is_empty() {
                unchecked.stale(format!(
                    "it has uncommitted changes since its checks: {}",
                    dirty.join(", ")
                ));
            }
            // After an already-completed merge the diff against the base may be
            // empty. Its verified receipt and ancestry establish that recovery.
            if !run.versioned()
                || !ws
                    .contains_commit(&run.repo, base, sha)
                    .await
                    .unwrap_or(false)
            {
                let plan = self.task_checks(run, task, dir, base).await;
                if !task
                    .report
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| receipt.commands == plan.declared)
                {
                    unchecked.stale("its effective acceptance commands changed".into());
                }
            }
        }

        Ok(unchecked)
    }

    /// Observe the acceptance evidence for reports with passing checks. Incomplete or
    /// failed executions remain in the report; only a potentially passing task needs Git.
    pub async fn task_verification(&self, run: &Run, task: &Task) -> Option<TaskVerification> {
        use TaskVerification::*;
        let report = &task.report;
        if report.forced.is_some()
            || report.interrupted
            || report.unchecked
            || checks_ok(report) != Some(true)
        {
            return None;
        }
        let Some(receipt) = &report.receipt else {
            return Some(Unknown);
        };
        if task.status == TaskStatus::Merged || report.merged_sha.is_some() {
            if task.status != TaskStatus::Merged {
                let Ok((base, _)) = self.base_of(run, task).await else {
                    return Some(Unknown);
                };
                let target = report.merged_sha.as_deref().unwrap_or_default();
                if report.merge_base.as_deref() != Some(base.as_str())
                    || !matches!(self.verified_integration(run, &base, target).await, Ok(true))
                {
                    return Some(Unknown);
                }
            }
            // Acceptance already happened: its persisted integration receipt is historical
            // evidence and the original checkout (or its parent) may have been removed.
            let (Some(merged), Some(verified)) = (&report.merged_sha, &report.verified_sha) else {
                return Some(Unknown);
            };
            return Some(if receipt.sha.is_empty() {
                Unknown
            } else if merged != &receipt.sha || verified != &receipt.sha {
                Stale
            } else if CheckResult::matches_commands(&report.checks, &receipt.commands) {
                Current
            } else {
                Unchecked
            });
        }
        if !matches!(task.status, TaskStatus::Passed | TaskStatus::Reviewing) {
            return Some(Unchecked);
        }
        let Ok((base, _)) = self.base_of(run, task).await else {
            return Some(Unknown);
        };
        let dir = task.worktree.as_deref().filter(|path| path.exists());
        let problems = match self.unverified_reasons(run, task, &base, dir).await {
            Ok(problems) => problems,
            Err(_) => return Some(Unknown),
        };
        if problems.stale {
            return Some(Stale);
        }
        if !problems.reasons.is_empty() {
            return Some(Unchecked);
        }
        if dir.is_none() {
            // The same recovery gate as ordinary acceptance: a missing checkout is
            // acceptable only when its verified commit is on the integration branch.
            return Some(match self.verified_integration(run, &base, &receipt.sha).await {
                Ok(true) => Current,
                _ => Unknown,
            });
        }
        Some(Current)
    }

    pub(super) async fn verified_integration(
        &self,
        run: &Run,
        base: &str,
        target: &str,
    ) -> Result<bool, CoreError> {
        if !run.versioned() {
            return Ok(false);
        }
        self.ws_for(run).contains_commit(&run.repo, base, target).await
    }

    /// [`TaskChecks`] for `task`, whose worktree is `dir` and whose changes are against
    /// `base`. A `crossagents.toml` that does not parse adds nothing here: the run's own
    /// checks refuse it before landing, with the reason.
    pub(super) async fn task_checks(
        &self,
        run: &Run,
        task: &Task,
        dir: &Path,
        base: &str,
    ) -> TaskChecks {
        let listed = if base.is_empty() {
            None
        } else {
            self.ws_for(run)
                .changed_files(dir, base)
                .await
                .inspect_err(|err| {
                    tracing::warn!(task = %task.key, error = %err, "cannot list the task's changes; running every task check");
                })
                .ok()
        };
        let mut declared = task.spec.acceptance.clone();
        let mut timeout = self.verifier.default_timeout();
        let check_dir = dir.to_path_buf();
        match tokio::task::spawn_blocking(move || crate::project::run_checks(&check_dir)).await {
            Ok(Ok(checks)) => {
                let project = checks.task_commands_for(listed.as_deref().unwrap_or(&[]));
                if !project.is_empty() {
                    timeout = timeout.max(checks.timeout);
                }
                for command in project {
                    if !declared.contains(&command) {
                        declared.push(command);
                    }
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(task = %task.key, error = %err, "cannot read the project's task checks")
            }
            Err(err) => {
                tracing::warn!(task = %task.key, error = %err, "cannot read the project's task checks")
            }
        }
        let env =
            crate::project::check_env(crate::project::CheckLevel::Task, base, listed.as_deref());
        TaskChecks {
            declared,
            timeout,
            env,
        }
    }
}

pub(super) fn task_json(task: &Task) -> Value {
    json!({
        "task_id": task.id,
        "key": task.key,
        "title": task.title,
        "status": task.status,
        "checks_ok": checks_ok(&task.report).map(|ok| {
            ok && matches!(task.status, TaskStatus::Passed | TaskStatus::Reviewing | TaskStatus::Merged)
                && !task.report.interrupted && task.report.failure.is_none() && task.report.forced.is_none()
                && task.report.verified_sha.as_ref().is_some_and(|sha| {
                    task.report.receipt.as_ref().is_some_and(|receipt| {
                        receipt.sha == *sha && receipt.spec == task.spec
                            && CheckResult::matches_commands(&task.report.checks, &receipt.commands)
                    })
                })
        }),
        "issuer": task.issuer,
        "assignee": task.assignee,
        "depends_on": task.depends_on,
        "stage": task.spec.stage,
        "progress": task.progress,
        "open_question": task.report.question,
    })
}

fn task_field<'a>(input: &'a Value, field: &str) -> Result<&'a str, CoreError> {
    input
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::Conflict(format!("invalid arguments: missing field `{field}`")))
}

impl Orchestrator {
    pub(crate) async fn task_of(&self, id: TaskId) -> Result<(Run, Task), CoreError> {
        let task = self.store.get_task(id).await?;
        let run = self.store.get_run(task.run_id).await?;
        Ok((run, task))
    }

    /// The id of the task named by `input.task`.
    pub(crate) async fn task_ref(
        &self,
        caller: &Agent,
        input: &Value,
    ) -> Result<TaskId, CoreError> {
        Ok(self.find_task(caller, task_field(input, "task")?).await?.id)
    }

    /// The id of the task named by `input.task_id`.
    pub(crate) async fn task_id_ref(
        &self,
        caller: &Agent,
        input: &Value,
    ) -> Result<TaskId, CoreError> {
        Ok(self
            .find_task(caller, task_field(input, "task_id")?)
            .await?
            .id)
    }

    /// The task named by `input.task`, with its run.
    pub(super) async fn task_arg(
        &self,
        caller: &Agent,
        input: &Value,
    ) -> Result<(Run, Task), CoreError> {
        let task = self.find_task(caller, task_field(input, "task")?).await?;
        let run = self.store.get_run(task.run_id).await?;
        Ok((run, task))
    }

    pub(super) fn require_issuer(run: &Run, task: &Task, caller: &Agent) -> Result<(), CoreError> {
        if task.issuer_or(run.planner) == caller.id {
            Ok(())
        } else {
            Err(CoreError::Conflict(format!(
                "only the issuer of #{} decides on it",
                task.key
            )))
        }
    }

    pub(super) fn require_assignee(task: &Task, caller: &Agent) -> Result<(), CoreError> {
        if task.assignee == Some(caller.id) {
            Ok(())
        } else {
            Err(CoreError::Conflict(format!(
                "#{} is not assigned to you",
                task.key
            )))
        }
    }

    /// Who may look into a task's worktree: its issuer, assignee, reviewer, or the run's lead.
    pub(super) fn require_insider(run: &Run, task: &Task, caller: &Agent) -> Result<(), CoreError> {
        let allowed = [
            Some(task.issuer_or(run.planner)),
            Some(run.planner),
            task.assignee,
            task.reviewer,
        ];
        if allowed.contains(&Some(caller.id)) {
            Ok(())
        } else {
            Err(CoreError::Conflict(format!(
                "#{} is not yours to inspect",
                task.key
            )))
        }
    }

    pub(crate) fn worktree(task: &Task) -> Result<PathBuf, CoreError> {
        task.worktree.clone().ok_or_else(|| {
            CoreError::Conflict(format!("#{} has no worktree yet (not started)", task.key))
        })
    }

    pub(crate) async fn store_task(&self, task: &mut Task) -> Result<(), CoreError> {
        task.updated_at = Utc::now();
        self.store.update_task(task).await
    }
}

/// `rel` inside `root`; paths leaving it are refused.
pub(super) fn inside(root: &Path, rel: &str) -> Result<PathBuf, CoreError> {
    let rel = Path::new(rel);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(CoreError::Conflict(format!(
            "{} must be a path inside the task's worktree",
            rel.display()
        )));
    }
    Ok(root.join(rel))
}

/// The lead's reason for waking a session, or a plain line when it gave none.
pub(super) fn reason_text(reason: Option<&str>) -> String {
    match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => r.to_owned(),
        None => "The lead asks you to carry on with this task.".to_owned(),
    }
}
