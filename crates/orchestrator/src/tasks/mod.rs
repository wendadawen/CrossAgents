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
use crossagents_core::{Agent, CoreError, Run, Task, TaskId, TaskReport};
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
        Some(report.checks.iter().all(|c| c.passed))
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

impl Orchestrator {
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
        "checks_ok": checks_ok(&task.report),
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
