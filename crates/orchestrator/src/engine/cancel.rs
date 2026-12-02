//! Atomic run cancellation, agent release, and worktree/build-cache cleanup.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossagents_core::{AgentId, CoreError, Run, RunId, RunStatus, Store, Task, TaskRunOutcome, TaskStatus};

use super::{Orchestrator, short};

/// The last part of a worktree's path: its tree name, which names its build directory.
fn tree_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The build directories tasks being verified may still be using, by run (`short` id) and tree:
/// their checkouts can go while the checks run (a run cancelled mid-verification, say), and
/// deleting what a check is writing to breaks it.
async fn targets_in_use(store: &dyn Store) -> HashMap<String, HashSet<String>> {
    let mut keep: HashMap<String, HashSet<String>> = HashMap::new();
    let Ok(runs) = store.list_runs().await else {
        return keep;
    };
    for run in runs {
        let Ok(tasks) = store.list_tasks(run.id).await else {
            continue;
        };
        for task in tasks
            .into_iter()
            .filter(|t| t.status == TaskStatus::Verifying)
        {
            if let Some(path) = &task.worktree {
                let tree = tree_name(path);
                keep.entry(short(run.id)).or_default().insert(tree.clone());
                // A later round's checkouts live under the first round's directory.
                if let Some(dir) = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                {
                    keep.entry(dir).or_default().insert(tree);
                }
            }
        }
    }
    keep
}

impl Orchestrator {
    fn cancel_cleanup_timeout(&self) -> Duration {
        *crate::engine::lock_unpoisoned(&self.cancel_timeout)
    }

    /// Cancels a run atomically:
    /// 1. Under the run lock, validates the run is non-terminal, pre-empts every non-terminal
    ///    task (including `TaskStatus::Verifying`), and persists `RunStatus::Cancelled` FIRST so
    ///    scheduling, dispatch, continuation, and in-flight verification callbacks immediately
    ///    stop.
    /// 2. Outside the run lock, runs agent stops, agent releases, lead commit (for grouped runs),
    ///    and workspace cleanup concurrently under bounded timeouts, logging any driver/git
    ///    failures without ever failing or rolling back the `Cancelled` state.
    pub async fn cancel(&self, id: RunId) -> Result<Run, CoreError> {
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if run.status.is_terminal() {
            return Err(CoreError::Conflict(format!(
                "run is already {:?}",
                run.status
            )));
        }
        let claims = self.store.list_claims(Some(id)).await.unwrap_or_default();
        let all_tasks = self.store.list_tasks(id).await?;
        let mut cancelled_tasks = Vec::new();
        for mut task in all_tasks.iter().cloned() {
            if task.status.is_terminal() {
                continue;
            }
            crossagents_core::Handoff::end(
                &mut task.handoffs,
                task.assignee,
                crossagents_core::HandoffOutcome::Cancelled,
            );
            task.assignee = None;
            task.reviewer = None;
            task.report.verification = None;
            task.report.failure = Some("run cancelled".into());
            crate::attempts::close_open(
                &mut task,
                TaskRunOutcome::Cancelled,
                Some("the run was cancelled".into()),
            );
            self.transition(&mut task, TaskStatus::Cancelled).await?;
            cancelled_tasks.push(task);
        }
        self.set_run_status(&mut run, RunStatus::Cancelled, Some("cancelled".into()))
            .await?;
        if run.work_id.is_some()
            && let Err(err) = self.store.release_agent(run.planner, id).await
        {
            tracing::warn!(run = %id, planner = %run.planner, error = %err, "cannot release planner claim on cancel");
        }
        drop(_guard);

        let timeout = self.cancel_cleanup_timeout();
        let stop_budget = timeout / 2;
        let cleanup_budget = timeout.saturating_sub(stop_budget).max(Duration::from_millis(1));

        // Wave 1: stop the planner and all claimed worker/reviewer agents concurrently.
        let mut stop_ids: Vec<AgentId> = vec![run.planner];
        for claim in &claims {
            if !stop_ids.contains(&claim.agent_id) {
                stop_ids.push(claim.agent_id);
            }
        }
        let stop_handles: Vec<_> = stop_ids
            .into_iter()
            .map(|agent_id| {
                let host = self.host.clone();
                tokio::spawn(async move {
                    if let Err(err) = host.stop_agent(agent_id).await {
                        tracing::warn!(run = %id, agent = %agent_id, error = %err, "cannot stop agent during run cancellation");
                    }
                })
            })
            .collect();
        if !await_handles_bounded(stop_handles, stop_budget).await {
            tracing::warn!(run = %id, "timed out waiting for agents to stop during run cancellation");
        }

        // Wave 2: concurrently commit lead (for grouped runs), release remaining claims,
        // and clean up task/integration worktrees (all best-effort).
        let any_problem = Arc::new(AtomicBool::new(false));
        let mut cleanup_futs: Vec<std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>>> =
            Vec::new();

        if run.work_id.is_some() {
            let run_ref = &run;
            cleanup_futs.push(Box::pin(async move {
                if let Err(err) = self
                    .commit_lead(run_ref, &format!("crossagents: {} (cancelled)", run_ref.title))
                    .await
                {
                    tracing::warn!(run = %id, error = %err, "cannot commit lead edits during run cancellation");
                }
            }));
        }

        let mut handled_claims = HashSet::new();
        for task in &cancelled_tasks {
            let task_claims: Vec<AgentId> = claims
                .iter()
                .filter(|c| c.task_id == Some(task.id))
                .map(|c| c.agent_id)
                .collect();
            for &agent_id in &task_claims {
                handled_claims.insert(agent_id);
            }
            let run_ref = &run;
            let any_problem = any_problem.clone();
            cleanup_futs.push(Box::pin(async move {
                let task_problem = Arc::new(AtomicBool::new(false));
                let claim_futs: Vec<_> = task_claims
                    .into_iter()
                    .map(|agent_id| {
                        let task_problem = task_problem.clone();
                        let any_problem = any_problem.clone();
                        async move {
                            if let Err(err) = self
                                .let_go_ending(id, agent_id, Some(TaskStatus::Cancelled))
                                .await
                            {
                                tracing::warn!(run = %id, task = %task.key, agent = %agent_id, error = %err, "cannot release task agent during run cancellation");
                                task_problem.store(true, Ordering::SeqCst);
                                any_problem.store(true, Ordering::SeqCst);
                            }
                        }
                    })
                    .collect();
                let _ = join_all_bounded(claim_futs, cleanup_budget).await;
                let released = !task_problem.load(Ordering::SeqCst);
                self.cleanup_worktree(run_ref, task, false, released).await;
            }));
        }

        for claim in &claims {
            if handled_claims.contains(&claim.agent_id)
                || (run.work_id.is_some() && claim.agent_id == run.planner)
            {
                continue;
            }
            let agent_id = claim.agent_id;
            let any_problem = any_problem.clone();
            cleanup_futs.push(Box::pin(async move {
                if let Err(err) = self.let_go_ending(id, agent_id, None).await {
                    tracing::warn!(run = %id, agent = %agent_id, error = %err, "cannot release agent during run cancellation");
                    any_problem.store(true, Ordering::SeqCst);
                }
            }));
        }

        if !join_all_bounded(cleanup_futs, cleanup_budget).await {
            tracing::warn!(run = %id, "timed out waiting for cleanup during run cancellation");
            any_problem.store(true, Ordering::SeqCst);
        }

        if run.work_id.is_none() && !any_problem.load(Ordering::SeqCst) {
            match tokio::time::timeout(
                cleanup_budget,
                self.checkout_unused(&run, &self.integration_path(&run)),
            )
            .await
            {
                Ok(Ok(true)) => {
                    let _ = tokio::time::timeout(cleanup_budget, self.remove_integration(&run))
                        .await;
                }
                Ok(Ok(false)) => {}
                Ok(Err(err)) => {
                    tracing::warn!(run = %id, error = %err, "cannot inspect integration checkout during run cancellation");
                }
                Err(_) => {
                    tracing::warn!(run = %id, "timed out inspecting integration checkout during run cancellation");
                }
            }
        }

        self.evict_run_maps(&run, &all_tasks, true).await;

        Ok(run)
    }

    /// What could not be confirmed stopped is returned, by words; whoever would delete its
    /// checkout must not.
    pub(crate) async fn release_agents_for(
        &self,
        task: &mut Task,
        ending: Option<TaskStatus>,
    ) -> Vec<String> {
        task.assignee = None;
        task.reviewer = None;
        let (_gone, problems) = self
            .let_go_task_ending(task.run_id, task.id, None, ending)
            .await;
        problems
    }

    /// Removes the task's checkout and branch, and then what it built in. `released` says its
    /// agents are confirmed gone: when they are not, the checkout stays (with a warning),
    /// because deleting the directory an agent still works in breaks it and any check still
    /// running there; its build directory stays with it.
    pub(crate) async fn cleanup_worktree(
        &self,
        run: &Run,
        task: &Task,
        delete_branch: bool,
        released: bool,
    ) {
        if !released {
            tracing::warn!(
                task = %task.key,
                "keeping the checkout and its build directory: it is not known that the agents using it stopped"
            );
            return;
        }
        let Some(path) = &task.worktree else { return };
        if !self.checkout_unused(run, path).await.unwrap_or(false) {
            tracing::warn!(task = %task.key, "keeping a checkout that is not unused and hub-owned");
            return;
        }
        let branch = task.branch.as_deref().filter(|_| delete_branch);
        match self.ws_for(run).remove(&run.repo, path, branch).await {
            Ok(()) => {
                let (root, key) = (self.config.worktrees.clone(), short(run.id));
                let tree = tree_name(path);
                tokio::task::spawn_blocking(move || {
                    for (dir, size) in crate::workspace::remove_target(&root, &key, &tree) {
                        tracing::info!(dir = %dir.display(), gb = size >> 30, "removed a worktree's build directory");
                    }
                });
                self.prune_build_cache();
            }
            Err(err) => tracing::warn!(task = %task.key, error = %err, "cannot remove worktree"),
        }
    }

    pub(crate) async fn remove_integration(&self, run: &Run) {
        if !self.owns_checkout(run, &self.integration_path(run)) {
            return;
        }
        let removed = self
            .ws_for(run)
            .remove(&run.repo, &self.integration_path(run), None)
            .await;
        let (root, key) = (self.config.worktrees.clone(), self.integration_key(run));
        match removed {
            // The run's own checkout built into `targets/integration`; only that one goes -
            // other trees may still be building in the same `targets` directory.
            Ok(()) => {
                tokio::task::spawn_blocking(move || {
                    for (dir, size) in crate::workspace::remove_target(&root, &key, "integration") {
                        tracing::info!(dir = %dir.display(), gb = size >> 30, "removed the run's build directory");
                    }
                });
            }
            Err(err) => {
                tracing::warn!(run = %run.id, error = %err, "cannot remove integration worktree")
            }
        }
        self.prune_build_cache();
    }

    /// Reclaims what a run no longer needs while it stays: the build directories whose
    /// checkout is gone, and the leftovers of a delete that could not finish. A task still
    /// being verified keeps its own, because its checks may be writing there. It never takes a
    /// tree whose checkout is still in place: a run whose lead left can still have work in it.
    /// Deleting the whole run reclaims everything at once (`workspace::remove_run_build_dirs`).
    pub(crate) async fn prune_run_build(&self, run: &Run) {
        let keep = self.run_targets_in_use(run.id).await;
        let (root, key) = (self.config.worktrees.clone(), short(run.id));
        let pruned = tokio::task::spawn_blocking(move || {
            crate::workspace::prune_run_targets(&root, &key, &keep)
        })
        .await;
        for (dir, size) in pruned.unwrap_or_default() {
            tracing::info!(dir = %dir.display(), gb = size >> 30, "removed a build directory");
        }
        self.prune_build_cache();
    }

    /// The build directories `run`'s tasks are using right now, by tree: a verification still
    /// running writes into its tree's, even after the checkout itself has gone.
    pub(crate) async fn run_targets_in_use(&self, run: RunId) -> HashSet<String> {
        self.store
            .list_tasks(run)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.status == TaskStatus::Verifying)
            .filter_map(|t| t.worktree.as_deref().map(tree_name))
            .collect()
    }

    /// A run that ended needs no build directory: every tree's under its `targets` goes (its
    /// own key's and, for a later round, the first round's key it builds under), except the
    /// trees of tasks still being verified, whose checks may be writing there. A key an open
    /// run builds under is left alone. Whatever cannot go now (Windows holding a file) is
    /// logged and retried by [`Self::sweep_worktrees`] at the next start.
    pub(crate) async fn remove_finished_targets(&self, run: &Run) {
        if !run.works_in_checkout() || !run.status.is_terminal() {
            return;
        }
        let runs = self.store.list_runs().await.unwrap_or_default();
        let open: HashSet<String> = runs
            .iter()
            .filter(|r| !r.status.is_terminal() && r.works_in_checkout())
            .flat_map(|r| [short(r.id), self.integration_key(r)])
            .collect();
        let mut keys = vec![short(run.id)];
        let key = self.integration_key(run);
        if !keys.contains(&key) {
            keys.push(key);
        }
        keys.retain(|k| !open.contains(k));
        if keys.is_empty() {
            return;
        }
        let in_use = targets_in_use(self.store.as_ref()).await;
        let root = self.config.worktrees.clone();
        let removed = tokio::task::spawn_blocking(move || {
            let mut gone = Vec::new();
            for key in keys {
                let keep = in_use.get(&key).cloned().unwrap_or_default();
                gone.extend(crate::workspace::remove_run_targets_except(
                    &root, &key, &keep,
                ));
            }
            gone
        })
        .await;
        for (dir, size) in removed.unwrap_or_default() {
            tracing::info!(run = %run.id, dir = %dir.display(), gb = size >> 30, "removed a finished run's build directory");
        }
        self.prune_build_cache();
    }

    /// At startup: what an earlier cleanup could not delete (Windows holds files an agent's
    /// process had open) is tried again. Beyond what [`Self::prune_build_cache`] already
    /// reclaims, this removes
    /// - `<worktrees>/<short>` directories no run owns any more (a delete that could not
    ///   finish), unless an agent lives in one;
    /// - the build directories of runs that ended ([`Self::remove_finished_targets`]);
    /// - the checkout of a landed run that is the last of its group
    ///   ([`Self::cleanup_after_land`]), which keeps it when it has uncommitted changes.
    ///
    /// It never touches an open run, an agent's directory or home, or a tree being verified.
    pub(crate) async fn sweep_worktrees(&self) {
        let root = self.config.worktrees.clone();
        let (Ok(runs), Ok(agents)) = (self.store.list_runs().await, self.store.list_agents().await)
        else {
            return;
        };
        let known: HashSet<String> = runs
            .iter()
            .flat_map(|r| [short(r.id), self.integration_key(r)])
            .collect();
        let scan_root = root.clone();
        let candidates: Vec<(String, std::path::PathBuf)> =
            tokio::task::spawn_blocking(move || {
                std::fs::read_dir(&scan_root)
                    .map(|d| {
                        d.flatten()
                            .filter_map(|entry| {
                                let path = entry.path();
                                path.is_dir().then(|| {
                                    (entry.file_name().to_string_lossy().into_owned(), path)
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
        let mut removed_any = false;
        for (name, path) in candidates {
            if name == "targets"
                || name.starts_with('.')
                || known.contains(&name)
                || agents
                    .iter()
                    .any(|a| a.cwd.starts_with(&path) || a.home().starts_with(&path))
            {
                continue;
            }
            let gone = path.clone();
            match tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&gone)).await {
                Ok(Ok(())) => {
                    removed_any = true;
                    tracing::info!(dir = %path.display(), "removed a directory no run owns");
                }
                Ok(Err(err)) => tracing::warn!(
                    dir = %path.display(),
                    error = %err,
                    "cannot remove a directory no run owns; retrying at the next startup"
                ),
                Err(_) => {}
            }
        }
        if removed_any {
            // Git still lists the working copies that were in them.
            let mut repos: Vec<&std::path::Path> = runs.iter().map(|r| r.repo.as_path()).collect();
            repos.sort();
            repos.dedup();
            for repo in repos {
                if let Err(err) = self.workspaces.prune(repo).await {
                    tracing::debug!(repo = %repo.display(), error = %err, "cannot prune worktrees");
                }
            }
        }
        for run in runs
            .iter()
            .filter(|r| r.status.is_terminal() && r.works_in_checkout())
        {
            if run.landed.is_some() {
                self.cleanup_after_land(run.id).await;
            }
            self.remove_finished_targets(run).await;
        }
    }

    /// Removes build directories nothing can be using, in the background (it walks gigabytes),
    /// then says whether what is left is over the soft budget: what is still in use is never
    /// deleted for the budget's sake, so being over it is a warning, not an action.
    /// At startup, and whenever a checkout or a run goes.
    pub(crate) fn prune_build_cache(&self) {
        let (root, limit) = (self.config.worktrees.clone(), self.config.build_cache_limit);
        let (store, bus) = (self.store.clone(), self.bus.clone());
        tokio::spawn(async move {
            let keep = targets_in_use(store.as_ref()).await;
            let pruned = tokio::task::spawn_blocking(move || {
                let gone = crate::workspace::prune_all_targets(&root, &keep);
                let used = crate::workspace::build_cache_size(&root);
                (gone, used)
            })
            .await;
            let Ok((gone, used)) = pruned else { return };
            for (dir, size) in gone {
                tracing::info!(dir = %dir.display(), gb = size >> 30, "removed a build directory");
            }
            if used > limit {
                tracing::warn!(
                    used_gb = used >> 30,
                    limit_gb = limit >> 30,
                    "the worktrees' build cache is over its soft budget; what is in use is kept"
                );
                let _ = bus.publish(crossagents_core::EventKind::BuildCache { used, limit }).await;
            }
        });
    }
}

async fn join_all_bounded<F: Future<Output = ()>>(futs: Vec<F>, timeout: Duration) -> bool {
    if futs.is_empty() {
        return true;
    }
    let mut pending: Vec<_> = futs.into_iter().map(Box::pin).collect();
    let work = std::future::poll_fn(|cx| {
        pending.retain_mut(|fut| fut.as_mut().poll(cx).is_pending());
        if pending.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    });
    tokio::time::timeout(timeout, work).await.is_ok()
}

async fn await_handles_bounded(
    handles: Vec<tokio::task::JoinHandle<()>>,
    timeout: Duration,
) -> bool {
    if handles.is_empty() {
        return true;
    }
    let mut pending = handles;
    let finished = tokio::time::timeout(timeout, async {
        for handle in pending.iter_mut() {
            let _ = handle.await;
        }
    })
    .await
    .is_ok();
    if !finished {
        for handle in pending {
            handle.abort();
        }
    }
    finished
}

#[cfg(test)]
impl Orchestrator {
    pub(crate) async fn release_agents(&self, task: &mut Task) -> Vec<String> {
        self.release_agents_for(task, None).await
    }
}
