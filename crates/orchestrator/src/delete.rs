//! Deleting a run: its row and tasks, the working copies it used and,
//! when the person says so, its branches. A hard delete — runs do not come back — so only a
//! run that ended can go, and a checkout with work that never landed asks first. Sessions
//! are not the run's: what it still holds is let go, nothing is
//! deleted. Events stay: the log only grows, and the trace outlives the run. So does the
//! record of what it did in its workspace (`history.rs`), which the delete marks, never drops.

use std::path::Path;

use crossagents_core::{CoreError, EventKind, Run, RunId};
use serde::Serialize;

use crate::claims::LetGo;
use crate::engine::{Orchestrator, short};

/// What to clean up along with a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteRun {
    /// Delete the run's branches too. Left out, a landed run's branches go (their work is on
    /// the base branch) and an unlanded run's stay (its changes exist nowhere else).
    pub branches: bool,
    /// Delete even when the run's checkout has uncommitted changes.
    pub force: bool,
}

/// What a delete cleaned up, and what it could not. A step that fails is a warning: the run
/// itself goes all the same, as `cancel` does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeletedRun {
    /// The sessions the run still held, by name: none is deleted.
    pub agents: DeletedRunAgents,
    /// The directories that went: the run's checkout, its tasks', and the build directory
    /// they shared.
    pub worktrees: Vec<String>,
    pub branches: Vec<String>,
    /// What could not be cleaned up, and why.
    pub warnings: Vec<String>,
}

/// What became of the sessions a deleted run still held. Those that
/// took part in it and are no longer its (gone home, archived, or working for another run)
/// are not listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeletedRunAgents {
    /// Agents working for it themselves, back in their workspace.
    pub returned: Vec<String>,
    /// Execution sessions it started, archived.
    pub archived: Vec<String>,
}

impl Orchestrator {
    /// Explicitly releases a finished run's sessions and managed checkouts, keeping its
    /// history and branches. This is the lifecycle boundary for future cleanup policies.
    pub(crate) async fn cleanup_run(&self, id: RunId, force: bool) -> Result<DeletedRun, CoreError> {
        let (done, _) = self
            .clean_run(
                id,
                DeleteRun {
                    branches: false,
                    force,
                },
                false,
            )
            .await?;
        Ok(done)
    }

    pub async fn delete_run(&self, id: RunId, opts: DeleteRun) -> Result<DeletedRun, CoreError> {
        let (done, deleted) = self.clean_run(id, opts, true).await?;
        if let Some((run, tasks)) = deleted {
            self.evict_run_maps(&run, &tasks, true).await;
        }
        Ok(done)
    }

    /// A run that ended and landed in its base has nothing left in its checkout that is not
    /// on the base: the checkout goes, the way [`Self::cleanup_run`] does it (the lead goes
    /// home, or is archived when it was copied for the run). Only for the last round of its
    /// group: a later round may still live there. It waits for the lead's turn to end (the
    /// lead lands mid-turn, from that very checkout), and keeps a checkout with uncommitted
    /// changes, saying so in the log. The branch stays; `run_next` builds a new checkout from
    /// it. Called after the run's locks are let go: it takes them itself.
    pub(crate) async fn cleanup_after_land(&self, id: RunId) {
        if let Err(err) = self.try_cleanup_after_land(id).await {
            tracing::warn!(run = %id, error = %err, "cannot clean up the landed run's checkout");
        }
    }

    async fn try_cleanup_after_land(&self, id: RunId) -> Result<(), CoreError> {
        let run = self.store.get_run(id).await?;
        if !run.works_in_checkout() || run.landed.is_none() || !run.status.is_terminal() {
            return Ok(());
        }
        if run.work_id.is_some()
            && self
                .store
                .list_runs()
                .await?
                .into_iter()
                .find(|r| r.work_id == run.work_id)
                .is_some_and(|latest| latest.id != id)
        {
            return Ok(());
        }
        let dir = self.integration_path(&run);
        if !path_exists(&dir).await || !self.owns_checkout(&run, &dir) {
            return Ok(());
        }
        let dirty = self.checkout_changes(&run).await?;
        if !dirty.is_empty() {
            tracing::warn!(
                run = %id,
                dir = %dir.display(),
                files = %dirty.join(", "),
                "the landed run's checkout has uncommitted changes; keeping it"
            );
            return Ok(());
        }
        let lead = self
            .store
            .get_agent(run.planner)
            .await
            .ok()
            .filter(|l| l.cwd == dir && l.archived_at.is_none());
        let copied = run
            .lead_note
            .as_deref()
            .is_some_and(|n| n.contains(crate::engine::COPIED_LEAD_NOTE));
        let mut lost = false;
        if let Some(lead) = &lead {
            if self.host.is_busy(lead.id).await {
                crate::engine::lock_unpoisoned(&self.land_cleanup).insert(lead.id, id);
                // Its turn may have ended in between, with nobody left to notice.
                if self.host.is_busy(lead.id).await
                    || crate::engine::lock_unpoisoned(&self.land_cleanup)
                        .remove(&lead.id)
                        .is_none()
                {
                    tracing::info!(run = %id, lead = %lead.name, "the landed run's checkout goes once its lead's turn ends");
                    return Ok(());
                }
            }
            lost = !copied
                && self.store.last_session_id(lead.id).await?.is_some()
                && !self.host.can_move(lead).await;
        }
        let done = self.cleanup_run(id, false).await?;
        for warning in &done.warnings {
            tracing::warn!(run = %id, warning = %warning, "after landing: keeping part of the run's checkout");
        }
        if !done.worktrees.is_empty() {
            tracing::info!(run = %id, removed = %done.worktrees.join(", "), "removed the landed run's checkout");
        }
        if lost && let Some(lead) = lead {
            let mut moved = self.store.get_agent(lead.id).await?;
            if moved.cwd != dir {
                self.mark_context_lost(
                    &mut moved,
                    format!(
                        "run「{}」落地后清理了执行目录 {}，{} 的驱动只能在原目录延续会话",
                        run.title,
                        dir.display(),
                        lead.name
                    ),
                )
                .await;
            }
        }
        Ok(())
    }

    /// Marks that `agent`'s next session cannot carry on its conversation
    /// ([`crossagents_core::CONTEXT_LOST`]), saying why.
    async fn mark_context_lost(&self, agent: &mut crossagents_core::Agent, why: String) {
        let mut config = match std::mem::take(&mut agent.config) {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        config.insert(crossagents_core::CONTEXT_LOST.into(), why.into());
        agent.config = serde_json::Value::Object(config);
        if let Err(err) = self
            .store
            .update_agent_config(agent.id, &agent.config)
            .await
        {
            tracing::warn!(agent = %agent.name, error = %err, "cannot mark the lost context");
        }
    }

    async fn clean_run(
        &self,
        id: RunId,
        opts: DeleteRun,
        delete: bool,
    ) -> Result<(DeletedRun, Option<(Run, Vec<crossagents_core::Task>)>), CoreError> {
        let work_id = self.store.get_run(id).await?.work_id;
        let _work_guard = if let Some(id) = work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        let _guard = self.lock(id).await;
        let run = self.store.get_run(id).await?;
        if run.work_id.is_some()
            && self
                .store
                .list_runs()
                .await?
                .into_iter()
                .find(|r| r.work_id == run.work_id)
                .is_some_and(|latest| latest.id != id)
        {
            return Err(CoreError::Conflict(
                "only the last round in a work group can be deleted or cleaned up".into(),
            ));
        }
        if !run.status.is_terminal() {
            return Err(CoreError::Conflict(format!(
                "the run is {:?}: cancel it first",
                run.status
            )));
        }
        // A verification still running is using its checkout: deleting now would pull it out
        // from under the checks.
        let verifying: Vec<String> = self
            .store
            .list_tasks(id)
            .await?
            .into_iter()
            .filter(|t| t.status == crossagents_core::TaskStatus::Verifying)
            .map(|t| t.key)
            .collect();
        if !verifying.is_empty() {
            return Err(CoreError::Conflict(format!(
                "#{} is still being verified; wait for its checks, then delete the run",
                verifying.join(", #")
            )));
        }
        // a. Work that is only in the checkout's files would go with it; the branch keeps
        // what was committed. Later edits and unfinished worker results must survive too.
        let mut dirty = self.checkout_changes(&run).await?;
        for task in self.store.list_tasks(id).await? {
            if let Some(path) = task.worktree.as_deref()
                && self.owns_checkout(&run, path)
                && path_exists(path).await
                && self.workspaces.versioned(path).await
            {
                dirty.extend(
                    self.workspaces
                        .uncommitted(path)
                        .await?
                        .into_iter()
                        .map(|file| format!("task #{}: {file}", task.key)),
                );
            }
        }
        if !dirty.is_empty() && !opts.force {
            return Err(CoreError::ConflictFiles {
                message: format!(
                    "{} has uncommitted changes, so cleaning it up would \
                     throw them away:\n{}\nCommit them, or delete it with force.",
                    self.integration_path(&run).display(),
                    dirty.join("\n")
                ),
                files: dirty,
            });
        }

        let mut done = DeletedRun::default();
        // b. What the run still holds, by its own claims only: an agent another run holds now
        // is not touched. The teammates themselves go home.
        let (gone, problems) = self.let_go_run(id).await;
        for problem in problems {
            done.warnings.push(problem);
        }
        for gone in gone {
            match gone {
                LetGo::Home(name) => done.agents.returned.push(name),
                LetGo::Archived(name) => done.agents.archived.push(name),
            }
        }

        // Finished runs released their scheduling claims without ending the conversation.
        // Only their own retained lead, still in their managed checkout and not claimed
        // elsewhere, belongs to this cleanup. Never take a session from a newer run.
        let dir = self.integration_path(&run);
        if self.owns_checkout(&run, &dir)
            && let Ok(lead) = self.store.get_agent(run.planner).await
            && lead.cwd == dir
            && lead.archived_at.is_none()
        {
            if self.store.claim_of(lead.id).await?.is_some() {
                done.warnings.push(format!(
                    "{} is still claimed; keeping its checkout",
                    lead.name
                ));
            } else if run
                .lead_note
                .as_deref()
                .is_some_and(|n| n.contains(crate::engine::COPIED_LEAD_NOTE))
            {
                match self.host.archive_agent_after_turn(lead.id).await {
                    Ok(true) => {
                        if !done.agents.archived.contains(&lead.name) {
                            done.agents.archived.push(lead.name);
                        }
                    }
                    Ok(false) => {
                        crate::engine::lock_unpoisoned(&self.leaving).insert(lead.id);
                        // Archival may have landed between the host call and registering
                        // the callback, exactly as in claims::put_away.
                        let archived = self
                            .store
                            .get_agent(lead.id)
                            .await?
                            .archived_at
                            .is_some();
                        if archived {
                            crate::engine::lock_unpoisoned(&self.leaving).remove(&lead.id);
                            if !done.agents.archived.contains(&lead.name) {
                                done.agents.archived.push(lead.name);
                            }
                        } else {
                            done.warnings.push(format!(
                                "{} is finishing its turn; keeping its checkout",
                                lead.name
                            ));
                        }
                    }
                    Err(err) => done
                        .warnings
                        .push(format!("cannot archive {}: {err}", lead.name)),
                }
            } else {
                match self.host.send_home(lead.id).await {
                    Ok(true) => {
                        if !done.agents.returned.contains(&lead.name) {
                            done.agents.returned.push(lead.name);
                        }
                    }
                    Ok(false) => done.warnings.push(format!(
                        "{} is finishing its turn; keeping its checkout",
                        lead.name
                    )),
                    Err(err) => done
                        .warnings
                        .push(format!("cannot send {} home: {err}", lead.name)),
                }
            }
        }
        // Any release failure conservatively keeps all checkouts and targets. Claims may
        // already have gone, so absence of a claim is not evidence that a process stopped.
        let released = done.warnings.is_empty();

        // c. What is left of the tasks' checkouts (a merged task's went when it merged).
        let tasks = self.store.list_tasks(id).await?;
        for task in &tasks {
            let Some(path) = &task.worktree else { continue };
            if !path_exists(path).await {
                continue;
            }
            if !released || !self.checkout_unused(&run, path).await? {
                done.warnings.push(format!(
                    "keeping task #{} checkout {}",
                    task.key,
                    path.display()
                ));
                continue;
            }
            match self.remove_worktree(&run, path).await {
                Ok(()) => done.worktrees.push(path.display().to_string()),
                Err(err) => done.warnings.push(format!(
                    "task #{}: cannot remove {}: {err}",
                    task.key,
                    path.display()
                )),
            }
        }

        // d. The background integration worktree an in-place run gathered its workers'
        // results in: the hub's own, never the person's directory. An unfinished apply keeps
        // it, so recovery can finish from its record.
        if released {
            match self.cleanup_inplace_base(&run).await {
                Ok(crate::inplace::InplaceCleanup::Removed(path)) => {
                    if delete {
                        self.forget_inplace_state(&run).await;
                    }
                    done.worktrees.push(path.display().to_string())
                }
                Ok(crate::inplace::InplaceCleanup::Kept(why)) => done.warnings.push(why),
                Ok(crate::inplace::InplaceCleanup::Nothing) => {
                    if delete {
                        self.forget_inplace_state(&run).await;
                    }
                }
                Err(err) => done.warnings.push(format!(
                    "cannot remove the run's integration workspace: {err}"
                )),
            }
        } else if self.inplace_base(&run).await?.is_some() {
            done.warnings.push(
                "keeping the run's integration workspace: its sessions were not released".into(),
            );
        }

        // e. The run's own checkout and the build directory its worktrees shared. An in-place
        // run works in the repository itself, which stays. An archived lead copied for the run
        // kept it as its directory; with the run gone nothing can bring it back, so the copy
        // goes back to its workspace, marked as unable to carry on its conversation there.
        if released && self.checkout_unused(&run, &dir).await? {
            let dir = self.integration_path(&run);
            if delete {
                self.move_out_of(&run, &dir).await;
            }
            if path_exists(&dir).await {
                match self.remove_worktree(&run, &dir).await {
                    Ok(()) => done.worktrees.push(dir.display().to_string()),
                    Err(err) => done
                        .warnings
                        .push(format!("cannot remove {}: {err}", dir.display())),
                }
            }
        }
        if path_exists(&dir).await
            && self.owns_checkout(&run, &dir)
            && !self.checkout_unused(&run, &dir).await?
        {
            done.warnings
                .push(format!("keeping occupied checkout {}", dir.display()));
        }
        if done.warnings.is_empty() {
            self.remove_run_build_into(&run, &mut done).await;
        } else {
            self.prune_run_build(&run).await;
        }

        // e. The branches, when they are the person's to lose: a landed run's carry nothing
        // that is not on the base branch, an unlanded one's carry everything.
        if delete && (opts.branches || run.merged_into_base()) {
            for branch in self.run_branches(&run, &tasks) {
                match self.ws_for(&run).delete_branch(&run.repo, &branch).await {
                    Ok(()) => done.branches.push(branch),
                    Err(err) => done
                        .warnings
                        .push(format!("cannot delete branch {branch}: {err}")),
                }
            }
        }

        // f. The run itself, then the word that it is gone. What it did stays in the
        // workspace's history (history.rs).
        let deleted = if delete {
            self.record_history(&run).await;
            self.store.delete_run(id).await?;
            self.publish(EventKind::RunDeleted { run_id: id }).await;
            Some((run, tasks))
        } else {
            None
        };
        Ok((done, deleted))
    }

    /// Ownership is an exact managed tree of this run, never the user's repository or an
    /// agent's home. Future shared workspaces/run_next must resolve their owner here.
    pub(crate) fn owns_checkout(&self, run: &Run, dir: &Path) -> bool {
        run.versioned()
            && dir != run.repo
            && (dir.parent() == Some(self.config.worktrees.join(short(run.id)).as_path())
                || dir == self.integration_path(run))
            && dir
                .file_name()
                .is_some_and(|n| n != "targets")
    }

    pub(crate) async fn checkout_unused(&self, run: &Run, dir: &Path) -> Result<bool, CoreError> {
        if !self.owns_checkout(run, dir) {
            return Ok(false);
        }
        for agent in self.store.list_agents().await? {
            if agent.home().starts_with(dir)
                || (agent.cwd.starts_with(dir) && agent.archived_at.is_none())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Puts the sessions whose directory is `dir` back in their workspace. One whose driver
    /// resumes a session only where it ran cannot carry on its conversation there, and is
    /// marked so ([`crossagents_core::CONTEXT_LOST`]): its next session is a new one, said
    /// out loud, not a resume that quietly starts over.
    async fn move_out_of(&self, run: &Run, dir: &Path) {
        for mut agent in self.store.list_agents().await.unwrap_or_default() {
            if agent.cwd != dir || agent.home() == dir {
                continue;
            }
            let had_session = self
                .store
                .last_session_id(agent.id)
                .await
                .ok()
                .flatten()
                .is_some();
            if had_session && !self.host.can_move(&agent).await {
                let reason = format!(
                    "run「{}」删除了，原执行目录 {} 也不在了，{} 的驱动只能在原目录延续会话",
                    run.title,
                    dir.display(),
                    agent.name
                );
                self.mark_context_lost(&mut agent, reason).await;
            }
            match self.store.update_agent_cwd(agent.id, agent.home()).await {
                Ok(()) => {
                    if let Ok(agent) = self.store.get_agent(agent.id).await {
                        self.publish(EventKind::AgentUpdated { agent }).await;
                    }
                }
                Err(err) => {
                    tracing::warn!(agent = %agent.name, error = %err, "cannot move the session home")
                }
            }
        }
    }

    /// The branches a run left behind: its own, and each task's.
    fn run_branches(&self, run: &Run, tasks: &[crossagents_core::Task]) -> Vec<String> {
        if !run.versioned() {
            return Vec::new();
        }
        let mut branches = Vec::new();
        // A lead in place has no branch of the run's; only its task branches and the hub's
        // integration branch (removed with its worktree) exist.
        if !run.branch.is_empty() {
            branches.push(run.branch.clone());
        }
        for task in tasks {
            if let Some(branch) = &task.branch
                && !branches.contains(branch)
            {
                branches.push(branch.clone());
            }
        }
        branches
    }

    /// The files the run's checkout changed and did not commit. Empty
    /// for a run working in the repository itself: that directory is not deleted.
    async fn checkout_changes(&self, run: &Run) -> Result<Vec<String>, CoreError> {
        if !run.works_in_checkout() {
            // The person's own directory is not a checkout this delete may touch.
            return Ok(Vec::new());
        }
        let dir = self.integration_path(run);
        // Gone, or no longer a checkout (a cancelled run's directory that Windows would not
        // let go of): whatever is left in it is not versioned work.
        if !path_exists(&dir).await || !self.workspaces.versioned(&dir).await {
            return Ok(Vec::new());
        }
        self.workspaces.uncommitted(&dir).await
    }

    /// Removes a working copy, waiting out the moment Windows needs before it lets go of a
    /// directory an agent's process had open. `git worktree remove` may remove the worktree and
    /// still fail on a file someone holds; what is left is then no longer a working copy, and
    /// deleting it is ours. Still there after that: the caller says so in a warning, and the
    /// run goes anyway.
    async fn remove_worktree(&self, run: &Run, path: &Path) -> Result<(), CoreError> {
        let mut last = None;
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            match self.ws_for(run).remove(&run.repo, path, None).await {
                Ok(()) => return Ok(()),
                Err(err) => last = Some(err),
            }
            if !path_exists(path).await {
                return Ok(());
            }
        }
        let rm_path = path.to_path_buf();
        if matches!(
            tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&rm_path)).await,
            Ok(Ok(()))
        ) {
            // Git still lists the working copy (`.git/worktrees/<name>`), which would keep its
            // branch from being deleted or checked out again.
            if let Err(err) = self.ws_for(run).prune(&run.repo).await {
                tracing::warn!(repo = %run.repo.display(), error = %err, "cannot prune worktrees");
            }
            return Ok(());
        }
        Err(last.unwrap_or_else(|| CoreError::Storage("cannot remove the working copy".into())))
    }

    /// Removes `<worktrees>/<short>/targets` (every tree's build directory) and the old
    /// `<short>/target`, then the run's directory once nothing else is in it; records what went.
    async fn remove_run_build_into(&self, run: &Run, done: &mut DeletedRun) {
        let key = short(run.id);
        let integration_key = self.integration_key(run);
        let integration_path = self.integration_path(run);
        let worktrees = self.config.worktrees.clone();
        let removed = tokio::task::spawn_blocking(move || {
            let mut paths = Vec::new();
            if integration_key != key && !integration_path.exists() {
                for (path, _) in
                    crate::workspace::remove_target(&worktrees, &integration_key, "integration")
                {
                    paths.push(path);
                }
            }
            for (path, _size) in crate::workspace::remove_run_build_dirs(&worktrees, &key) {
                paths.push(path);
            }
            // Fails while a task's checkout is still there; those are removed above.
            let _ = std::fs::remove_dir(worktrees.join(&key));
            paths
        })
        .await
        .unwrap_or_default();
        for path in removed {
            done.worktrees.push(path.display().to_string());
        }
        self.prune_build_cache();
    }
}

async fn path_exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use async_trait::async_trait;
    use chrono::Utc;
    use crossagents_core::{
        Agent, AgentId, CoreError, Envelope, EventBus, LandMode, MessageId, MessageSource, Run,
        RunConfig, RunId, RunMode, RunPolicy, RunStatus, Store, Task, TaskId, TaskReport,
        TaskSpec, TaskStatus, WorkspaceVcs,
    };
    use crossagents_store_sqlite::SqliteStore;
    use serde_json::{Value, json};

    use crate::engine::{Orchestrator, OrchestratorConfig, short};
    use crate::host::AgentHost;
    use crate::verify::Verifier;
    use crate::workspace::{Synced, WorkspaceProvider};

    struct StubHost;
    #[async_trait]
    impl AgentHost for StubHost {
        async fn send(&self, _: AgentId, _: MessageSource, _: String) -> Result<(), CoreError> {
            Ok(())
        }
        async fn send_envelope(&self, _: AgentId, _: Envelope, _: bool) -> Result<(), CoreError> {
            Ok(())
        }
        async fn interrupt(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn withdraw(&self, _: AgentId, _: MessageId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn notify(
            &self,
            _: AgentId,
            _: &str,
            _: &str,
            _: crossagents_core::NoticeClass,
        ) -> Result<(), CoreError> {
            Ok(())
        }
        async fn spawn_agent(&self, _: Agent) -> Result<Agent, CoreError> {
            Err(CoreError::Unsupported("spawn".into()))
        }
        async fn available_models(&self, _: &str) -> Result<Vec<String>, CoreError> {
            Ok(Vec::new())
        }
        fn denied_name_words(&self) -> Vec<String> {
            Vec::new()
        }
        async fn set_model(&self, _: AgentId, _: Option<String>) -> Result<Agent, CoreError> {
            Err(CoreError::Unsupported("model".into()))
        }
        async fn usage_report(&self, _: Option<RunId>) -> Result<Value, CoreError> {
            Ok(json!({}))
        }
        async fn archive_agent(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn stop_agent(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
    }

    struct StubWs;
    #[async_trait]
    impl WorkspaceProvider for StubWs {
        async fn versioned(&self, _: &Path) -> bool {
            true
        }
        async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
            Ok("main".into())
        }
        async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
            Ok(())
        }
        async fn commit_all(&self, _: &Path, _: &str) -> Result<bool, CoreError> {
            Ok(false)
        }
        async fn diff_stat(&self, _: &Path, _: &str) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn diff(&self, _: &Path, _: &str, _: &[String]) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn branch_diff(&self, _: &Path, _: &str, _: &str) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn merge(&self, _: &Path, _: &str, _: &str) -> Result<(), CoreError> {
            Ok(())
        }
        async fn land(
            &self,
            _: &Path,
            _: &str,
            _: &str,
            _: LandMode,
            _: &str,
        ) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn checkout(&self, _: &Path, _: &str, _: &Path) -> Result<(), CoreError> {
            Ok(())
        }
        async fn sync_base(&self, _: &Path, _: &str) -> Result<Synced, CoreError> {
            Ok(Synced::UpToDate)
        }
        async fn remove(&self, _: &Path, _: &Path, _: Option<&str>) -> Result<(), CoreError> {
            Ok(())
        }
        async fn delete_branch(&self, _: &Path, _: &str) -> Result<(), CoreError> {
            Ok(())
        }
        async fn uncommitted(&self, _: &Path) -> Result<Vec<String>, CoreError> {
            Ok(vec!["dirty.txt".into()])
        }
    }

    struct StubChecks;
    #[async_trait]
    impl Verifier for StubChecks {
        async fn check(&self, _: &Path, _: &[String]) -> Vec<crossagents_core::CheckResult> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn delete_predicates_distinguish_in_place_git_run_from_worktree_and_unversioned() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let worktrees = dir.path().join("worktrees");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            Arc::new(EventBus::new(store)),
            Arc::new(StubHost),
            Arc::new(StubWs),
            Arc::new(StubChecks),
            OrchestratorConfig {
                worktrees: worktrees.clone(),
                locks: dir.path().join("locks"),
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        let now = Utc::now();
        let lead = AgentId::new();
        let run = Run {
            origin_chat_id: None,
            work_id: None,
            continuation: None,
            id: RunId::new(),
            title: "in-place git".into(),
            request: "check".into(),
            planner: lead,
            status: RunStatus::Completed,
            config: RunConfig {
                worker: lead,
                reviewer: None,
                auto_approve: true,
                max_attempts: 1,
                team: Vec::new(),
                policy: RunPolicy::default(),
            },
            repo: repo.clone(),
            base_branch: "main".into(),
            branch: String::new(),
            mode: RunMode::in_place(WorkspaceVcs::Git),
            note: None,
            plan: Vec::new(),
            lead_note: None,
            landed: None,
            summary: None,
            checks: Vec::new(),
            checks_state: None,
            checks_snapshot: None,
            checks_commit: None,
            nothing_to_land: false,
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at: now,
            updated_at: now,
        };
        let task_wt = worktrees.join(short(run.id)).join("task-a");
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: "a".into(),
            title: "a".into(),
            spec: TaskSpec::default(),
            depends_on: Vec::new(),
            issuer: Some(lead),
            assignee: None,
            reviewer: None,
            worker_template: None,
            reviewer_template: None,
            worker_fresh: true,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status: TaskStatus::Merged,
            attempts: 1,
            runs: Vec::new(),
            nudges: 0,
            branch: Some("crossagents/task-a".into()),
            worktree: Some(task_wt.clone()),
            report: TaskReport::default(),
            parent: None,
            progress: None,
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        };

        assert!(!orchestrator.owns_checkout(&run, &repo));
        assert!(orchestrator.owns_checkout(&run, &task_wt));
        assert_eq!(
            orchestrator.run_branches(&run, &[task]),
            vec!["crossagents/task-a".to_owned()]
        );
        assert!(orchestrator.checkout_changes(&run).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn delete_run_evicts_in_memory_maps_after_lock_release() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let orchestrator = Orchestrator::new_with_providers(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            Arc::new(StubHost),
            Arc::new(StubWs),
            Arc::new(StubChecks),
            OrchestratorConfig {
                worktrees: dir.path().join("worktrees"),
                locks: dir.path().join("locks"),
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        let now = Utc::now();
        let lead = AgentId::new();
        let worker = AgentId::new();
        let run = Run {
            origin_chat_id: None,
            work_id: None,
            continuation: None,
            id: RunId::new(),
            title: "evict".into(),
            request: "check".into(),
            planner: lead,
            status: RunStatus::Completed,
            config: RunConfig {
                worker,
                reviewer: None,
                auto_approve: true,
                max_attempts: 1,
                team: vec![worker],
                policy: RunPolicy::default(),
            },
            repo,
            base_branch: "main".into(),
            branch: "crossagents/evict".into(),
            mode: RunMode::worktree(),
            note: None,
            plan: Vec::new(),
            lead_note: None,
            landed: None,
            summary: None,
            checks: Vec::new(),
            checks_state: None,
            checks_snapshot: None,
            checks_commit: None,
            nothing_to_land: false,
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at: now,
            updated_at: now,
        };
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: "a".into(),
            title: "a".into(),
            spec: TaskSpec::default(),
            depends_on: Vec::new(),
            issuer: Some(lead),
            assignee: Some(worker),
            reviewer: None,
            worker_template: None,
            reviewer_template: None,
            worker_fresh: true,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status: TaskStatus::Merged,
            attempts: 1,
            runs: Vec::new(),
            nudges: 0,
            branch: None,
            worktree: None,
            report: TaskReport::default(),
            parent: None,
            progress: None,
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        store.insert_run(&run).await.unwrap();
        store.insert_task(&task).await.unwrap();

        // Populate every per-run/task/agent map.
        drop(orchestrator.lock_run(run.id).await);
        orchestrator.record_context(worker, 42_000);
        crate::engine::lock_unpoisoned(&orchestrator.stage_wakeups)
            .entry(run.id)
            .or_default()
            .insert(1);
        crate::engine::lock_unpoisoned(&orchestrator.bounces)
            .insert((task.id, "reviewer".into()), 2);
        crate::engine::lock_unpoisoned(&orchestrator.review_reminders)
            .insert((task.id, worker, 1));
        assert!(orchestrator.has_lock(run.id).await);

        orchestrator
            .delete_run(run.id, super::DeleteRun::default())
            .await
            .unwrap();

        assert!(!orchestrator.has_lock(run.id).await);
        assert!(orchestrator.context_of(worker).is_none());
        assert!(
            !crate::engine::lock_unpoisoned(&orchestrator.stage_wakeups).contains_key(&run.id)
        );
        assert!(
            !crate::engine::lock_unpoisoned(&orchestrator.bounces)
                .keys()
                .any(|(tid, _)| *tid == task.id)
        );
        assert!(
            !crate::engine::lock_unpoisoned(&orchestrator.review_reminders)
                .iter()
                .any(|(tid, _, _)| *tid == task.id)
        );
    }
}
