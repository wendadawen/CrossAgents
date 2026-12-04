//! Segments of a teammate's life: what the hub keeps
//! about the stretch a teammate spends on a task — the CLI session it runs in, and who waits
//! for it while it is busy with another task. Starting, rejoining and ending a segment is in
//! `claims.rs`; here is what follows the teammate's session and what makes a task wait.

use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, NoticeClass, Run, RunStatus, Task, TaskStatus,
};

use crate::brief;
use crate::engine::{Orchestrator, short};
use crate::workspace::{ReviewWorkspace, worktree_path};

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
        for run in runs {
            {
                let _guard = self.lock(run.id).await;
                self.cleanup_closed_reviews(&run).await;
            }
            if run.status != RunStatus::Running {
                continue;
            }
            if !self
                .dispatch_roster(&run)
                .await
                .is_ok_and(|roster| roster.admits(agent))
            {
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
        let team = self.assignment_scope(run).await?;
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

impl Orchestrator {
    pub(crate) fn review_root(&self, run: &Run) -> std::path::PathBuf {
        worktree_path(&self.config.worktrees, &short(run.id), "")
    }

    /// Remove a review tree only after all agent placements have been confirmed elsewhere.
    pub(crate) async fn cleanup_review_checkout(&self, run: &Run, path: &std::path::Path) {
        if !ReviewWorkspace::is_review_path(path)
            || !self.checkout_unused(run, path).await.unwrap_or(false)
        {
            return;
        }
        if let Err(err) = self.ws_for(run).remove(&run.repo, path, None).await {
            tracing::warn!(dir = %path.display(), error = %err, "cannot clean review checkout");
            return;
        }
        if let Some(tree) = path.file_name().and_then(|name| name.to_str()) {
            let root = self.config.worktrees.clone();
            let key = short(run.id);
            let tree = tree.to_owned();
            tokio::task::spawn_blocking(move || {
                crate::workspace::remove_target(&root, &key, &tree)
            });
        }
    }

    /// Reconcile retired or unfinished placements, including a crash just after the verdict
    /// or after reserving a checkout. Active attempts are left exactly as the reviewer left them.
    /// Called while the run is locked (or when releasing its reviewer under that lock).
    pub(crate) async fn cleanup_closed_reviews(&self, run: &Run) {
        if !run.versioned() {
            return;
        }
        let dir = self.review_root(run);
        let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
            return;
        };
        let mut paths = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if ReviewWorkspace::is_review_path(&path) {
                paths.push(path);
            }
        }
        if paths.is_empty() {
            return;
        }
        let (Ok(tasks), Ok(claims), Ok(agents)) = (
            self.store.list_tasks(run.id).await,
            self.store.list_claims(Some(run.id)).await,
            self.store.list_agents().await,
        ) else {
            return;
        };
        for path in paths {
            let active = tasks.iter().any(|task| {
                !run.status.is_terminal()
                    && task.status == TaskStatus::Reviewing
                    && task.report.review_workspace.as_ref() == Some(&path)
                    && claims.iter().any(|claim| {
                        claim.task_id == Some(task.id)
                            && claim.role == ClaimRole::Reviewer
                            && Some(claim.agent_id) == task.reviewer
                    })
            });
            if active {
                continue;
            }
            for agent in agents
                .iter()
                .filter(|agent| agent.cwd == path && agent.home() != path)
            {
                // send_home can defer until the turn ends. The next idle event retries
                // this cleanup; after a restart the durable cwd is reconciled here too.
                if matches!(self.store.claim_of(agent.id).await, Ok(None))
                    && let Err(err) = self.host.send_home(agent.id).await
                {
                    tracing::warn!(agent = %agent.id, error = %err, "cannot return the reviewer home");
                }
            }
            self.cleanup_review_checkout(run, &path).await;
        }
    }
}
