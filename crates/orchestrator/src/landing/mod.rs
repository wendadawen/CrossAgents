//! The end of a run: landing the run branch on the base branch and
//! closing the run. The lead does both when the policy lets it; the person can always.

mod checks;
mod merge;

use chrono::Utc;
use crossagents_core::{
    Agent, CheckResult, ChecksState, CoreError, EventKind, HumanItem, HumanItemKind,
    HumanItemStatus, Landing, Run, RunDeliveryState, RunId, RunStatus, RunVerification, Task, TaskId, TaskReport, TaskSpec,
    TaskStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::{Orchestrator, first_line};
use crate::tools::args;
use crate::{brief, project};

/// What landing did: landed, or waits for a task that resolves conflicts with the base.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LandOutcome {
    Landed(Landing),
    Deferred {
        task: String,
        conflicts: Vec<String>,
    },
}

/// Why a run did not land yet, while its sync task runs; cleared once it lands.
pub(super) const SYNC_NOTE_END: &str = "land again once it is merged";

/// How a closing note says the result waits for the person; cleared once it lands.
pub(super) const AWAITING_LAND: &str = "等你落地";

/// How many times the lead's landing checks again when the checkout moved during its checks.
pub(super) const LAND_ATTEMPTS: usize = 3;

/// Whether the checks on record ran on `commit` and passed every one of `commands`.
pub(super) fn passed_on(run: &Run, commit: &str, commands: &[String]) -> bool {
    run.checks_state == Some(ChecksState::Ran)
        && run.checks_commit.as_deref() == Some(commit)
        && run.checks_expected.as_deref() == Some(commands)
        && CheckResult::matches_commands(&run.checks, commands)
}

impl Orchestrator {
    pub(crate) async fn sync_resolved(&self, run: &mut Run, task: &Task) -> Result<(), CoreError> {
        let resolved = run.note.as_deref().is_some_and(|n| {
            n.ends_with(SYNC_NOTE_END) && n.contains(&format!("task #{} ", task.key))
        });
        if resolved {
            run.note = None;
            run.updated_at = Utc::now();
            self.store.update_run(run).await?;
        }
        Ok(())
    }

    /// A task for the run's worker: merge the base branch into the run branch and resolve
    /// `files`. Reopens a finished run so it gets done. Returns the task's key.
    pub(super) async fn sync_task(
        &self,
        run: &mut Run,
        tasks: &[Task],
        files: &[String],
        detail: &str,
        baseline: &str,
    ) -> Result<String, CoreError> {
        let stem: String = format!("sync-{baseline}")
            .to_lowercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .take(28)
            .collect();
        let mut n = 1usize;
        let key = loop {
            let candidate = if n == 1 {
                stem.clone()
            } else {
                format!("{stem}-{n}")
            };
            if !tasks.iter().any(|t| t.key == candidate) {
                break candidate;
            }
            n += 1;
        };
        let base = baseline;
        let goal = format!(
            "{base} gained commits after this run started, and they conflict with the run's \
             changes, so the run cannot land. In your worktree, run `git merge {base}`, resolve \
             the conflicts so that both sides' changes survive, run the tests, commit, and \
             task_complete.\n\nConflicting files:\n{}",
            files
                .iter()
                .map(|f| format!("- {f}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let now = Utc::now();
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: key.clone(),
            title: format!("Resolve conflicts with {base}"),
            spec: TaskSpec {
                goal,
                scope: Default::default(),
                interfaces: Vec::new(),
                acceptance: Vec::new(),
                references: vec![format!("conflict hunks when merging {base}:\n{detail}")],
                ..TaskSpec::default()
            },
            depends_on: Vec::new(),
            issuer: Some(run.planner),
            parent: None,
            assignee: None,
            reviewer: None,
            worker_template: Some(run.config.worker),
            reviewer_template: None,
            worker_fresh: true,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status: TaskStatus::Pending,
            attempts: 0,
            runs: Vec::new(),
            nudges: 0,
            branch: None,
            worktree: None,
            report: TaskReport::default(),
            progress: None,
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        self.store.insert_task(&task).await?;
        self.publish(EventKind::TaskStatusChanged {
            run_id: run.id,
            id: task.id,
            key: key.clone(),
            from: TaskStatus::Pending,
            to: TaskStatus::Pending,
            assignee: None,
        })
        .await;
        let note = format!(
            "{base} moved and conflicts with the run in {}; task #{key} resolves it, {SYNC_NOTE_END}",
            files.join(", ")
        );
        if run.status == RunStatus::Running {
            run.note = Some(note.clone());
            run.updated_at = now;
            self.store.update_run(run).await?;
        } else {
            self.set_run_status(run, RunStatus::Running, Some(note.clone()))
                .await?;
        }
        self.notice(
            run.planner,
            &format!("run:{}:sync", run.id),
            &format!("Not landed: {note}."),
            crossagents_core::NoticeClass::Decide,
        )
        .await;
        self.schedule(run).await?;
        Ok(key)
    }

    pub(crate) async fn run_finish_tool(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            summary: String,
            #[serde(default)]
            cancel_open: bool,
            #[serde(default)]
            message: Option<String>,
        }
        let a: A = args(input)?;
        let run = self.led_run(caller).await?;
        let run = {
            let _guard = self.lock(run.id).await;
            let mut run = self.store.get_run(run.id).await?;
            self.resume_user_wait_locked(&mut run).await?;
            run
        };
        // What the lead changed itself and did not commit, under its message.
        let message = a
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| first_line(&a.summary, 72));
        self.commit_lead(&run, &message).await?;
        self.require_run_checks(&run, "run_finish").await?;
        let run = self.finish_with_verification(run.id, Some(a.summary), a.cancel_open, true).await?;
        Ok(json!({
            "status": run.status,
            "landed": run.landed,
            "delivery": run.delivery,
            "checks": brief::verification(&run),
        }))
    }

    /// Closes the run with its task, delivery and verification outcomes. Open tasks are refused
    /// unless `cancel_open`. The person gets the summary, with every decision that was a
    /// default rather than theirs.
    ///
    /// Once it ended, what it built goes (`remove_finished_targets`): every build directory
    /// of the run but those of tasks still being verified. A run that has landed already loses
    /// its checkout too (`cleanup_after_land`); one that has not keeps it for the person.
    pub async fn finish(
        &self,
        id: RunId,
        summary: Option<String>,
        cancel_open: bool,
    ) -> Result<Run, CoreError> {
        self.finish_with_verification(id, summary, cancel_open, false).await
    }

    async fn finish_with_verification(
        &self,
        id: RunId,
        summary: Option<String>,
        cancel_open: bool,
        lead: bool,
    ) -> Result<Run, CoreError> {
        let (mut run, finished) = self.finish_locked(id, summary, cancel_open, lead).await?;
        if finished && run.status.is_terminal() {
            self.remove_finished_targets(&run).await;
            if run.landed.is_some() {
                self.cleanup_after_land(id).await;
            }
        }
        // Workers' results reach the person's directory once the run has ended
        //. Idempotent: a second close writes nothing.
        if run.status.is_terminal() {
            self.apply_in_place_after_finish(&run).await;
            if run.leads_in_place() {
                run.delivery = Some(self.project_delivery(&run).await);
            }
            let tasks = self.store.list_tasks(id).await.unwrap_or_default();
            self.evict_run_maps(&run, &tasks, true).await;
        }
        Ok(run)
    }

    async fn finish_locked(
        &self,
        id: RunId,
        summary: Option<String>,
        cancel_open: bool,
        lead: bool,
    ) -> Result<(Run, bool), CoreError> {
        // The count of open tasks, their cancellation and the close itself are one decision:
        // under the run's lock, no task can be added or finished between them.
        let _guard = self.lock(id).await;
        let open = self
            .store
            .list_tasks(id)
            .await?
            .into_iter()
            .filter(|t| !t.status.is_terminal())
            .count();
        if open > 0 && !cancel_open {
            return Err(CoreError::Conflict(format!(
                "{open} task(s) still open; finish them, or pass cancel_open to cancel them"
            )));
        }
        let mut run = self.store.get_run(id).await?;
        if run.status.is_terminal() {
            return Ok((run, false));
        }
        self.resume_user_wait_locked(&mut run).await?;
        if open > 0 {
            for task_row in self.store.list_tasks(id).await? {
                if task_row.status.is_terminal() {
                    continue;
                }
                let latest_run = self.store.get_run(id).await?;
                if latest_run.status.is_terminal() {
                    return Ok((latest_run, false));
                }
                let mut task = self.store.get_task(task_row.id).await?;
                if task.status.is_terminal() {
                    continue;
                }
                crossagents_core::Handoff::end(
                    &mut task.handoffs,
                    task.assignee,
                    crossagents_core::HandoffOutcome::Cancelled,
                );
                let released = self
                    .release_agents_for(&mut task, Some(TaskStatus::Cancelled))
                    .await;
                self.cleanup_worktree(&latest_run, &task, false, released.is_empty())
                    .await;
                task.report.failure = Some("cancelled when the run finished".into());
                self.transition(&mut task, TaskStatus::Cancelled).await?;
            }
        }
        run = self.store.get_run(id).await?;
        if run.status.is_terminal() {
            return Ok((run, false));
        }
        run.summary = summary.clone();
        // Ended by the person (or with no message from the lead): keep the lead's edits.
        self.commit_lead(&run, &format!("crossagents: {}", run.title))
            .await?;
        let tasks = self.store.list_tasks(id).await?;
        // A landed branch may no longer differ from its base, but it delivered work.
        let changed = run.landed.is_some() || self.has_changes(&run).await?;
        let delivery = self.project_delivery(&run).await;
        if lead && changed && run.landed.is_none() {
            self.require_checks_current(&run).await?;
        }
        run.nothing_to_land = run.works_in_checkout() && delivery.state == RunDeliveryState::NoChanges;
        run.delivery = Some(delivery);
        self.finish_run(&mut run, &tasks, changed).await?;

        // The closing note for the person: the lead's words, then what the hub knows.
        let mut text = summary.unwrap_or_else(|| format!("「{}」已结束。", run.title));
        let merged = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Merged)
            .count();
        // A lead that did the work itself has no tasks to count.
        text.push_str("\n\n— ");
        if !tasks.is_empty() {
            text.push_str(&format!("{merged}/{} 个任务已合并，", tasks.len()));
            let failed = tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Failed)
                .count();
            let cancelled = tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Cancelled)
                .count();
            if failed > 0 {
                text.push_str(&format!("{failed} 个失败，"));
            }
            if cancelled > 0 {
                text.push_str(&format!("{cancelled} 个取消，"));
            }
        }
        let delivery = run.delivery.as_ref().expect("delivery recorded when finishing");
        match delivery.state {
            RunDeliveryState::InPlace if changed => text.push_str(&format!("改动已直接写在 {}", run.repo.display())),
            RunDeliveryState::Merged | RunDeliveryState::Squashed => text.push_str(&format!("已合并到 {}（{}）", delivery.target.as_deref().unwrap_or(&run.base_branch), delivery.reference.as_deref().unwrap_or_default())),
            RunDeliveryState::PrOpened => text.push_str(&format!("已创建 PR：{}", delivery.reference.as_deref().unwrap_or_default())),
            RunDeliveryState::Pending => text.push_str(&format!("结果在 {}，{AWAITING_LAND}", run.branch)),
            RunDeliveryState::Unknown => text.push_str("交付状态未知"),
            _ => text.push_str("没有改动"),
        }
        match delivery.verification {
            RunVerification::Verified | RunVerification::Failed => {
                let passed = run.checks.iter().filter(|c| c.passed()).count();
                text.push_str(&format!("\n验收（{}）：{passed}/{} 通过", project::FILE, run.checks.len()));
                if let Some(bad) = run.checks.iter().find(|c| !c.passed()) {
                    text.push_str(&format!("，没通过的是 `{}`", bad.command));
                }
            }
            RunVerification::Stale => text.push_str("\n验收：旧版本有检查记录，当前版本未验证"),
            RunVerification::Unverified if changed || run.checks_state.is_some() => text.push_str("\n验收：未执行验证"),
            RunVerification::Unverified => {}
        }
        let defaults = self.defaulted_decisions(id).await?;
        if !defaults.is_empty() {
            text.push_str("\n\n没等到你回答、按默认执行的决定：");
            for item in &defaults {
                text.push_str(&format!(
                    "\n- {} → {}",
                    item.text.lines().next().unwrap_or_default(),
                    item.answer.as_deref().unwrap_or("?")
                ));
            }
        }
        let note = HumanItem {
            id: format!("n-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]),
            detail: None,
            kind: HumanItemKind::Notice,
            from: run.planner,
            run_id: Some(id),
            task_id: None,
            text,
            options: Vec::new(),
            default: None,
            timeout_at: None,
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: None,
            created_at: Utc::now(),
        };
        self.store.put_human_item(&note).await?;
        self.publish(EventKind::HumanAsked { item: note }).await;
        Ok((run, true))
    }

    /// Ended runs whose checkout `lead` lives in.
    async fn runs_lived_in(&self, lead: &Agent) -> Result<Vec<Run>, CoreError> {
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .store
            .list_runs()
            .await?
            .into_iter()
            .filter(|r| {
                r.planner == lead.id
                    && r.status.is_terminal()
                    && self.owns_checkout(r, &self.integration_path(r))
                    && !lead.home().starts_with(self.integration_path(r))
                    && lead.cwd == self.integration_path(r)
            })
            .filter(|r| seen.insert(self.integration_path(r)))
            .collect())
    }

    /// `lead` was archived or is being removed: the checkout it kept
    /// after its run ended goes. What it changed since is committed first; the run branch
    /// goes too when nothing on it waits for the person (landed, or nothing changed).
    ///
    /// Its build directories follow the rule the rest of the hub uses:
    /// only the ones whose checkout is gone go, and a task still being verified keeps its own,
    /// so a run that other work still uses is not torn down from here.
    pub async fn lead_left(&self, lead: &Agent) -> Result<(), CoreError> {
        'runs: for run in self.runs_lived_in(lead).await? {
            let mut guard = Some(self.lock(run.id).await);
            let dir = self.integration_path(&run);
            if !dir.exists() {
                continue;
            }
            if self.store.claim_of(lead.id).await?.is_some()
                || self.store.list_agents().await?.iter().any(|a| {
                    a.id != lead.id
                        && (a.home().starts_with(&dir)
                            || (a.cwd.starts_with(&dir) && a.archived_at.is_none()))
                })
            {
                continue;
            }
            let after = self
                .commit_lead(&run, &format!("crossagents: {} (after the run)", run.title))
                .await?;
            let waiting = after || (!run.merged_into_base() && self.has_changes(&run).await?);
            let branch = (!waiting).then_some(run.branch.as_str());
            // Windows lets go of a directory a moment after the process that had it ends, and
            // the agent was archived just now: a working copy that cannot be removed yet is
            // tried again before this is said to have failed, as `delete.rs` does for the same
            // reason. The branch goes after it, and only once (deleting it twice would fail).
            let mut failure = None;
            for attempt in 0..3 {
                if attempt > 0 {
                    guard.take();
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    guard = Some(self.lock(run.id).await);
                    if !dir.exists() || self.store.get_run(run.id).await.is_err() {
                        continue 'runs;
                    }
                    if self.store.claim_of(lead.id).await?.is_some()
                        || self.store.list_agents().await?.iter().any(|a| {
                            a.id != lead.id
                                && (a.home().starts_with(&dir)
                                    || (a.cwd.starts_with(&dir) && a.archived_at.is_none()))
                        })
                    {
                        continue 'runs;
                    }
                }
                match self.ws_for(&run).remove(&run.repo, &dir, None).await {
                    Ok(()) => {
                        failure = None;
                        break;
                    }
                    Err(err) => failure = Some(err),
                }
            }
            let _guard = guard;
            if let Some(err) = failure {
                return Err(err);
            }
            if let Some(branch) = branch {
                self.ws_for(&run).delete_branch(&run.repo, branch).await?;
            }
            self.prune_run_build(&run).await;
        }
        // A lead that worked in its own directory kept no checkout of the hub's, but its run
        // gathered the workers' results in one: leaving takes that with it.
        for run in self.store.list_runs().await? {
            if run.planner != lead.id
                || !run.status.is_terminal()
                || !(run.leads_in_place() && run.versioned())
            {
                continue;
            }
            let _guard = self.lock(run.id).await;
            match self.cleanup_inplace_base(&run).await {
                Ok(crate::inplace::InplaceCleanup::Removed(path)) => {
                    tracing::info!(run = %run.id, dir = %path.display(), "removed the run's integration workspace")
                }
                Ok(crate::inplace::InplaceCleanup::Kept(why)) => {
                    tracing::info!(run = %run.id, why = %why, "keeping the run's integration workspace")
                }
                Ok(crate::inplace::InplaceCleanup::Nothing) => {}
                Err(err) => {
                    tracing::warn!(run = %run.id, error = %err, "cannot remove the run's integration workspace")
                }
            }
        }
        Ok(())
    }

    /// An archived lead was restored: it gets a checkout of its run branch back, or of a
    /// fresh one from the base when that branch was removed. Then the conversation is back
    /// but what the run did is not, and the person is told: a landing does not say the base
    /// has it now (a pull request may never have merged; a merge may have been reverted).
    pub async fn lead_returned(&self, lead: &Agent) -> Result<(), CoreError> {
        for run in self.runs_lived_in(lead).await? {
            let _guard = self.lock(run.id).await;
            let dir = self.integration_path(&run);
            if dir.exists() {
                continue;
            }
            let ws = self.ws_for(&run);
            if ws.checkout(&run.repo, &run.branch, &dir).await.is_err() {
                ws.create(&run.repo, &run.branch, &run.base_branch, &dir)
                    .await?;
                let landed = match &run.landed {
                    None => String::new(),
                    Some(l) if l.mode == crossagents_core::LandMode::Pr => format!(
                        "；run 曾开过 PR（{}），不一定已经合入 {}",
                        l.reference, run.base_branch
                    ),
                    Some(l) => format!(
                        "；run 曾落地到 {}（{}），没有核对那些改动现在是否还在",
                        run.base_branch, l.reference
                    ),
                };
                self.publish(EventKind::AgentWarning {
                    id: lead.id,
                    message: format!(
                        "对话保留了，但原执行代码没有恢复：run 分支 {} 已经删除，检出按 {} 重新建立{landed}",
                        run.branch, run.base_branch
                    ),
                })
                .await;
            }
        }
        Ok(())
    }
}
