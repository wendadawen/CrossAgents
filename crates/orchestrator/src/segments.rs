//! Segments of a teammate's life: what the hub keeps
//! about the stretch a teammate spends on a task — the CLI session it runs in, and who waits
//! for it while it is busy with another task. Starting, rejoining and ending a segment is in
//! `claims.rs`; here is what follows the teammate's session and what makes a task wait.

use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, NoticeClass, Run, RunStatus, Task, TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;

/// What `task.progress` starts with while a task's review waits for its reviewer.
pub(crate) const REVIEW_WAITS: &str = "review waits: ";

/// What `task.progress` starts with while a task waits for the teammate it is for.
pub(crate) const NOT_STARTED: &str = "not started: ";

impl Orchestrator {
    /// The CLI session an agent on a task started or resumed is the session of its segment:
    /// written on the task, so that rework, answers and reminders rejoin it. Ignored for an
    /// agent that holds no task.
    pub(crate) async fn note_session(&self, agent: AgentId, session_id: String) {
        let Ok(Some(claim)) = self.store.claim_of(agent).await else {
            return;
        };
        let (Some(task_id), false) = (claim.task_id, claim.fresh) else {
            return;
        };
        let _guard = self.lock(claim.run_id).await;
        let Ok(mut task) = self.store.get_task(task_id).await else {
            return;
        };
        if task.status.is_terminal() {
            return;
        }
        let slot = match claim.role {
            ClaimRole::Worker if task.assignee == Some(agent) => &mut task.worker_session,
            ClaimRole::Reviewer if task.reviewer == Some(agent) => &mut task.reviewer_session,
            _ => return,
        };
        if slot.as_deref() == Some(session_id.as_str()) {
            return;
        }
        *slot = Some(session_id);
        task.updated_at = chrono::Utc::now();
        if let Err(err) = self.store.update_task(&task).await {
            tracing::warn!(task = %task.key, error = %err, "cannot record the segment's session");
        }
    }

    /// `agent` is free again: whatever waited for it is tried again — a task that did not
    /// start because it was busy, a review that waited for it as reviewer.
    pub(crate) async fn retry_waiting(&self, agent: AgentId) {
        let Ok(runs) = self.store.list_runs().await else {
            return;
        };
        for run in runs.into_iter().filter(|r| r.status == RunStatus::Running) {
            if !(run.config.team.contains(&agent) || run.config.worker == agent) {
                continue;
            }
            let Ok(tasks) = self.store.list_tasks(run.id).await else {
                continue;
            };
            let waiting = tasks.iter().any(|t| {
                matches!(t.status, TaskStatus::Pending | TaskStatus::Passed)
                    && t.progress
                        .as_deref()
                        .is_some_and(|p| p.starts_with(NOT_STARTED) || p.starts_with(REVIEW_WAITS))
            });
            if !waiting {
                continue;
            }
            let _guard = self.lock(run.id).await;
            let Ok(mut run) = self.store.get_run(run.id).await else {
                continue;
            };
            if let Err(err) = self.schedule(&mut run).await {
                tracing::warn!(run = %run.id, error = %err, "cannot start what waited for a teammate");
            }
        }
    }

    /// Reviews that waited for their reviewer (it was busy) are opened now if it is free.
    /// Called with the run's lock held, when the run moves on.
    pub(crate) async fn retry_waiting_reviews(&self, run: &Run) {
        let Ok(tasks) = self.store.list_tasks(run.id).await else {
            return;
        };
        for mut task in tasks.into_iter().filter(|t| {
            t.status == TaskStatus::Passed
                && t.progress
                    .as_deref()
                    .is_some_and(|p| p.starts_with(REVIEW_WAITS))
        }) {
            let worker = task.assignee.unwrap_or(run.planner);
            self.after_verified(run, &mut task, worker).await;
        }
    }

    /// `agent` may be given a task of `run`: it is on the run's team (the Leader itself
    /// too). Tasks are not given to anyone outside the work group's team.
    pub(crate) async fn require_teammate(&self, run: &Run, agent: &Agent) -> Result<(), CoreError> {
        if self.store.session_domain(agent.id).await? != crossagents_core::SessionDomain::Team
            || self.store.team_work(agent.id).await? != run.work_id {
            return Err(CoreError::Conflict(format!("{} is not on this run's team: session belongs to another domain or group", agent.name)));
        }
        if agent.id == run.planner {
            return Ok(());
        }
        let team = self.team_of(run).await?;
        if team.iter().any(|a| a.id == agent.id) {
            return Ok(());
        }
        let names: Vec<&str> = team.iter().map(|a| a.name.as_str()).collect();
        Err(CoreError::Conflict(format!(
            "{} is not on this run's team ({}): tasks go to teammates of the work group, or to the lead itself",
            agent.name,
            if names.is_empty() {
                "empty".to_owned()
            } else {
                names.join(", ")
            }
        )))
    }

    /// The task waits for its reviewer: said on the task, and its issuer hears one quiet line.
    pub(crate) async fn review_waits(&self, run: &Run, task: &mut Task, why: &str) {
        let said = format!("{REVIEW_WAITS}{why}");
        if task.progress.as_deref() == Some(said.as_str()) {
            // Still waiting for the same reason: said already.
            return;
        }
        task.progress = Some(said);
        task.updated_at = chrono::Utc::now();
        if let Err(err) = self.store.update_task(task).await {
            tracing::warn!(task = %task.key, error = %err, "cannot record that a review waits");
        }
        self.notice(
            task.issuer_or(run.planner),
            &format!("task:{}:review", task.id),
            &format!(
                "{} passed its checks; its review waits for its reviewer: {why}. The hub opens it when the reviewer is free.",
                brief::task_ref(task)
            ),
            NoticeClass::Silent,
        )
        .await;
    }
}
