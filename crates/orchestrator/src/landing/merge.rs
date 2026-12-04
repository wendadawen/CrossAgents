use chrono::Utc;
use crossagents_core::{
    Agent, CoreError, EventKind, HumanItemKind, LandMode, LandPolicy, Landing, Run, RunId,
    RunDelivery, RunStatus, RunVerification,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;
use crate::tools::args;
use crate::workspace::Synced;
use crate::brief;

use super::{AWAITING_LAND, LAND_ATTEMPTS, LandOutcome, SYNC_NOTE_END};

impl Orchestrator {
    pub(crate) async fn run_land_tool(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let id = self.led_run(caller).await?.id;
        let out = self.land_as_lead(caller, input).await?;
        // Out of the run's locks: the cleanup takes them. The lead is mid-turn here, so a
        // finished run's checkout goes once that turn ends.
        if !out["landed"].is_null() {
            self.cleanup_after_land(id).await;
        }
        Ok(out)
    }

    async fn land_as_lead(&self, caller: &Agent, input: Value) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            mode: Option<LandMode>,
            #[serde(default)]
            message: Option<String>,
        }
        let a: A = args(input)?;
        let run = self.led_run(caller).await?;
        let _work_guard = if let Some(id) = run.work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        let mode = match (run.config.policy.land, a.mode) {
            (LandPolicy::Manual, _) => {
                return Err(CoreError::Conflict(
                    "this run leaves landing to the person: finish it with run_finish, they land it from the run page; do not merge it into the base branch yourself"
                        .into(),
                ));
            }
            (LandPolicy::Pr, Some(mode)) if mode != LandMode::Pr => {
                return Err(CoreError::Conflict(
                    "this run may only open a pull request (mode pr)".into(),
                ));
            }
            (LandPolicy::Pr, _) => LandMode::Pr,
            (LandPolicy::Auto, mode) => mode.unwrap_or(LandMode::Merge),
        };
        let message = a
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty());
        let json = |outcome| match outcome {
            LandOutcome::Landed(landing) => json!({ "landed": landing }),
            LandOutcome::Deferred { task, conflicts } => json!({
                "landed": null,
                "deferred": { "task": task, "conflicts": conflicts },
            }),
        };
        // What lands is what was checked: the base comes into the run branch first, then
        // the checks run on the result, then it merges. The checks can take minutes, so they
        // run outside the run's lock; should the checkout move meanwhile (the base gained
        // more, the lead committed), it is brought in and checked again.
        for _ in 0..LAND_ATTEMPTS {
            let (run, checked) = {
                let _guard = self.lock(run.id).await;
                let mut run = self.store.get_run(run.id).await?;
                if let Some(outcome) = self.ready_to_land(&mut run).await? {
                    return Ok(json(outcome));
                }
                let head = self.head_of(&run).await?;
                (run, head)
            };
            self.require_run_checks(&run, "run_land").await?;
            let (verified, outcome, landed_ids) = {
                let _guard = self.lock(run.id).await;
                let mut run = self.store.get_run(run.id).await?;
                if let Some(outcome) = self.ready_to_land(&mut run).await? {
                    return Ok(json(outcome));
                }
                if self.head_of(&run).await? != checked {
                    continue;
                }
                let (outcome, landed_ids) =
                    self.merge_run(run.clone(), mode, &caller.name, message).await?;
                let landed_run = self.store.get_run(run.id).await?;
                (brief::verification(&landed_run), outcome, landed_ids)
            };
            self.dismiss_landed_notices(&landed_ids).await?;
            let mut out = json(outcome);
            out["checks"] = verified.into();
            let landed_run = self.store.get_run(run.id).await?;
            out["delivery"] = serde_json::to_value(self.project_delivery(&landed_run).await)
                .map_err(|err| CoreError::Storage(err.to_string()))?;
            return Ok(out);
        }
        Err(CoreError::Conflict(format!(
            "{} kept changing while the project's checks ran, so what would land was never \
             checked; call run_land again",
            run.base_branch
        )))
    }

    /// The commit the run's checkout has, to tell whether it moved.
    async fn head_of(&self, run: &Run) -> Result<String, CoreError> {
        self.ws_for(run).head(&self.integration_path(run)).await
    }

    async fn dismiss_landed_notices(&self, landed_ids: &[RunId]) -> Result<(), CoreError> {
        if landed_ids.is_empty() {
            return Ok(());
        }
        for item in self.store.list_human_items(true).await? {
            if item.run_id.is_some_and(|id| landed_ids.contains(&id))
                && item.kind == HumanItemKind::Notice
                && item.text.contains(AWAITING_LAND)
            {
                self.dismiss_human(&item.id).await?;
            }
        }
        Ok(())
    }

    /// Lands the run branch on its base branch. Every task must have ended and at least one
    /// merged. Landing twice returns the first landing. What the base gained meanwhile is
    /// merged into the run branch first; when that conflicts, a task to resolve it goes to
    /// the run's worker and landing waits for it. `message` is the
    /// landing commit's, as the lead wrote it to the project's rules; none gets the hub's.
    /// The project's checks are not run: the person lands from the run page regardless.
    pub async fn land(
        &self,
        id: RunId,
        mode: LandMode,
        by: &str,
        message: Option<&str>,
    ) -> Result<(), CoreError> {
        let (outcome, landed_ids) = self.land_locked(id, mode, by, message).await?;
        // The closing note asked the person to land; dismiss outside the run/work locks to
        // preserve `card lock -> run lock` order.
        self.dismiss_landed_notices(&landed_ids).await?;
        // What landed is on the base now: a finished run's checkout goes (cleanup_after_land),
        // out of the run's locks, which the cleanup takes itself.
        if matches!(outcome, LandOutcome::Landed(_)) {
            self.cleanup_after_land(id).await;
        }
        Ok(())
    }

    async fn land_locked(
        &self,
        id: RunId,
        mode: LandMode,
        by: &str,
        message: Option<&str>,
    ) -> Result<(LandOutcome, Vec<RunId>), CoreError> {
        let work_id = self.store.get_run(id).await?.work_id;
        let _work_guard = if let Some(id) = work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if let Some(outcome) = self.ready_to_land(&mut run).await? {
            return Ok((outcome, Vec::new()));
        }
        self.merge_run(run, mode, by, message).await
    }

    /// Everything before merging, under the run's lock: refuses a run that cannot land,
    /// commits the lead's edits and brings in what the base gained. `Some` when that settles
    /// it: landed already, or waiting for a task that resolves conflicts with the base.
    async fn ready_to_land(&self, run: &mut Run) -> Result<Option<LandOutcome>, CoreError> {
        let id = run.id;
        if let Some(landing) = run.landed.clone() {
            self.resume_user_wait_locked(run).await?;
            return Ok(Some(LandOutcome::Landed(landing)));
        }
        // A lead in the person's directory has no branch of the hub's: its changes are
        // already where the person works, and there is nothing to merge anywhere
        if run.leads_in_place() && run.versioned() {
            return Err(CoreError::Conflict(
                "this run's lead works in your own directory and the hub keeps no branch for \
                 it: the changes are already there, so there is nothing to land. Close the run \
                 with run_finish"
                    .into(),
            ));
        }
        // Another run whose lead works in this directory holds it: a merge into it would
        // write under that lead.
        if let Some(holder) = self.dir_holder(&run.repo).await?
            && holder.id != id
        {
            return Err(CoreError::Conflict(crate::dirlock::busy(
                &holder, &run.repo,
            )));
        }
        // A solo lead stays in Planning until it finishes; it can land its own work first.
        // A failed run may still carry work worth keeping. Empty branches are refused below.
        if !matches!(
            run.status,
            RunStatus::Planning | RunStatus::Running | RunStatus::Completed | RunStatus::Failed
        ) {
            return Err(CoreError::Conflict(format!("the run is {:?}", run.status)));
        }
        let tasks = self.store.list_tasks(id).await?;
        let baseline = self.round_base(run).await?.0;
        let open: Vec<&str> = tasks
            .iter()
            .filter(|t| !t.status.is_terminal())
            .map(|t| t.key.as_str())
            .collect();
        if !open.is_empty() {
            return Err(CoreError::Conflict(format!(
                "tasks still open: {}; accept, drop or cancel them first",
                open.join(", ")
            )));
        }
        self.resume_user_wait_locked(run).await?;
        self.commit_lead(run, &format!("crossagents: {}", run.title))
            .await?;
        let mut compared = run.clone();
        compared.base_branch = baseline.clone();
        if !self.has_changes(&compared).await? {
            return Err(CoreError::Conflict(
                "the run branch changes nothing, so there is nothing to land".into(),
            ));
        }
        if run.works_in_checkout() {
            // A finished run has no integration worktree any more; check the branch out again.
            let shared = self.integration_path(run);
            // An earlier round can still be landed independently while the retained lead
            // is on a later branch. Never commit or switch that lead's checkout for it.
            let historical =
                shared.exists() && self.workspaces.current_branch(&shared).await? != run.branch;
            let integration = if historical {
                crate::workspace::worktree_path(
                    &self.config.worktrees,
                    &crate::engine::short(run.id),
                    "landing",
                )
            } else {
                shared
            };
            if !integration.exists() {
                self.workspaces
                    .checkout(&run.repo, &run.branch, &integration)
                    .await?;
            }
            if let Synced::Conflicts { files, detail } =
                self.workspaces.sync_base(&integration, &baseline).await?
            {
                if historical {
                    return Err(CoreError::Conflict(format!(
                        "the earlier round conflicts with {baseline}; resolve {} on its branch {} before landing: {detail}",
                        integration.display(),
                        run.branch
                    )));
                }
                let key = self
                    .sync_task(run, &tasks, &files, &detail, &baseline)
                    .await?;
                return Ok(Some(LandOutcome::Deferred {
                    task: key,
                    conflicts: files,
                }));
            }
            if historical {
                self.workspaces
                    .remove(&run.repo, &integration, None)
                    .await?;
            }
            // The target may already contain an equivalent change (e.g. a cherry-pick).
            // Syncing its current content can reduce the run's contribution to zero.
            if !self.has_changes(&compared).await? {
                return Err(CoreError::Conflict("the synchronized run changes nothing, so there is nothing to land".into()));
            }
        }
        Ok(None)
    }

    /// Merges the run branch, made [`Self::ready_to_land`], into its base, under the run's lock.
    async fn merge_run(
        &self,
        mut run: Run,
        mode: LandMode,
        by: &str,
        message: Option<&str>,
    ) -> Result<(LandOutcome, Vec<RunId>), CoreError> {
        let id = run.id;
        let stored = self.store.get_run(id).await?;
        let (baseline, parents) = self.round_base(&stored).await?;
        let rounds = self.store.list_runs().await?;
        let mut group: Vec<_> = rounds
            .iter()
            .filter(|r| run.work_id.is_some() && r.work_id == run.work_id)
            .collect();
        group.sort_by_key(|r| (r.created_at, r.id));
        let number = |id| {
            group
                .iter()
                .position(|r| r.id == id)
                .map(|n| n + 1)
                .unwrap_or(1)
        };
        let carried: Vec<_> = parents.into_iter().filter(|r| r.landed.is_none()).collect();
        let landed_ids: Vec<_> = std::iter::once(id)
            .chain(carried.iter().map(|r| r.id))
            .collect();
        let mut message = message
            .map(str::to_owned)
            .unwrap_or_else(|| format!("crossagents: {}", run.title));
        if !carried.is_empty() {
            message.push_str(&format!(
                "\n\n连带落地：{}",
                carried
                    .iter()
                    .map(|r| format!("第 {} 轮（{}）", number(r.id), r.title))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        run.base_branch = baseline;
        // Read again here, right before the merge: a run may have taken the directory since
        // the checks above. Landing refuses rather than merge there.
        let holder = self.dir_holder(&run.repo).await?;
        let holder = holder.filter(|h| h.id != id);
        let source_before = self.ws_for(&run).branch_head(&run.repo, &run.branch).await.ok();
        let reference = self
            .ws_for(&run)
            .land_held(
                &run.repo,
                &run.base_branch,
                &run.branch,
                mode,
                &message,
                holder.as_ref(),
            )
            .await?;
        let landing = Landing {
            mode,
            by: by.to_owned(),
            reference,
            at: Utc::now(),
        };
        // A PR receipt names the actual pushed version separately from its URL.
        let source_after = self.ws_for(&run).branch_head(&run.repo, &run.branch).await.ok();
        let source = source_before.filter(|before| source_after.as_ref() == Some(before));
        run.delivery = Some(RunDelivery {
            state: mode.delivery_state(),
            reference: Some(landing.reference.clone()),
            target: Some(run.base_branch.clone()),
            version: if mode == LandMode::Pr { source } else { Some(landing.reference.clone()) },
            verification: RunVerification::Unverified,
        });
        run.landed = Some(landing.clone());
        run.delivery = Some(self.project_delivery(&run).await);
        run.pending_since = None;
        if run
            .note
            .as_deref()
            .is_some_and(|n| n.ends_with(SYNC_NOTE_END))
        {
            run.note = None;
        }
        run.updated_at = Utc::now();
        self.store.update_run(&run).await?;
        // The landing is part of what the run did: its history says so too.
        self.record_history(&run).await;
        self.publish(EventKind::RunLanded {
            id,
            landing: landing.clone(),
        })
        .await;
        for mut parent in carried {
            let _guard = self.lock(parent.id).await;
            parent = self.store.get_run(parent.id).await?;
            if parent.landed.is_some() {
                continue;
            }
            let carried_landing = Landing {
                by: format!("随第 {} 轮落地", number(id)),
                ..landing.clone()
            };
            // A carried round shares the actual receipt and version of the delivery.
            parent.delivery = run.delivery.clone();
            parent.landed = Some(carried_landing.clone());
            parent.delivery = Some(self.project_delivery(&parent).await);
            parent.pending_since = None;
            if parent
                .note
                .as_deref()
                .is_some_and(|n| n.ends_with(SYNC_NOTE_END))
            {
                parent.note = None;
            }
            parent.updated_at = Utc::now();
            self.store.update_run(&parent).await?;
            self.record_history(&parent).await;
            self.publish(EventKind::RunLanded {
                id: parent.id,
                landing: carried_landing,
            })
            .await;
        }
        Ok((LandOutcome::Landed(landing), landed_ids))
    }
}
