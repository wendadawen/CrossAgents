//! Open and describe a review of a verified task.

use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, EventKind, Run, SegmentPlan, SegmentSession, Task,
    TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief;
use crate::engine::Orchestrator;
use crate::tools::args;
use crate::workspace::ReviewWorkspace;

use crate::tasks::task_json;

pub(super) struct OpenReview<'a> {
    pub(super) template: AgentId,
    pub(super) fresh: bool,
    pub(super) restore: bool,
    pub(super) focus: Option<&'a str>,
    pub(super) from: AgentId,
}

impl Orchestrator {
    pub(crate) async fn review_request(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            #[serde(default)]
            reviewer: Option<String>,
            #[serde(default)]
            focus: Option<String>,
            /// `false`: the reviewer itself, with its conversation; unset, the task's plan
            /// decides for its own reviewer and a named one is a new segment too.
            #[serde(default)]
            fresh: Option<bool>,
            #[serde(default)]
            restore: bool,
        }
        let (run, task) = self.task_arg(caller, &input).await?;
        Self::require_issuer(&run, &task, caller)?;
        let a: A = args(input)?;
        let _guard = self.lock(run.id).await;
        let run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(task.id).await?;
        Self::require_issuer(&run, &task, caller)?;
        let template = match &a.reviewer {
            // Any session of the caller's workspace may review. Someone outside it is refused.
            Some(name) => self.address_workspace(caller, name).await?.id,
            None => task
                .reviewer_template
                .or(run.config.reviewer)
                .ok_or_else(|| {
                    CoreError::Conflict("name a reviewer: this run has none by default".into())
                })?,
        };
        let fresh = a
            .fresh
            .unwrap_or(a.reviewer.is_some() || task.reviewer_fresh);
        if task.report.merged_sha.is_some() {
            return Err(CoreError::Conflict(
                "the task is already integrated; finish its acceptance".into(),
            ));
        }
        if task.status == TaskStatus::Reviewing {
            return Ok(json!({ "task": task_json(&task), "repeated": true }));
        }
        if task.status != TaskStatus::Passed {
            return Err(CoreError::Conflict(format!(
                "#{} is {:?}; reviews are for tasks reported done",
                task.key, task.status
            )));
        }
        let reviewer = self
            .open_review_locked(
                &run,
                &mut task,
                OpenReview {
                    template,
                    fresh,
                    restore: a.restore,
                    focus: a.focus.as_deref(),
                    from: caller.id,
                },
            )
            .await?;
        Ok(json!({ "task": task_json(&task), "reviewer": reviewer.name }))
    }

    /// Opens a review of `task` (passed) by `template`: a fresh session of it, or the template
    /// itself with its conversation. The verified commit and the round are recorded on the task
    /// (`reviewed_sha`, `review_attempt`), so the verdict can be bound to them; the brief carries
    /// them, and the last round's findings with the worker's answers. The caller holds the run's
    /// lock.
    pub(super) async fn open_review_locked(
        &self,
        run: &Run,
        task: &mut Task,
        req: OpenReview<'_>,
    ) -> Result<Agent, CoreError> {
        let OpenReview {
            template,
            fresh,
            restore,
            focus,
            from,
        } = req;
        let attempt = task
            .report
            .review_attempt
            .checked_add(1)
            .ok_or_else(|| CoreError::Conflict("review attempt counter exhausted".into()))?;
        let me = self.store.get_agent(template).await?;
        self.require_teammate(run, &me).await?;
        let cwd = Self::worktree(task)?;
        let ws = self.ws_for(run);
        let sha = ws.head(&cwd).await?;
        if !run.versioned() {
            return Err(CoreError::Conflict(
                "a review requires a verified Git checkout".into(),
            ));
        }
        if !task.receipt_matches(&sha, task.reviewer_template.or(run.config.reviewer))
            || task.report.verified_sha.as_deref() != Some(sha.as_str())
            || !ws.uncommitted(&cwd).await?.is_empty()
        {
            return Err(CoreError::Conflict(
                "the verification is stale; verify the task before opening a review".into(),
            ));
        }
        let review = ReviewWorkspace::new(&self.review_root(run), task, attempt, sha.clone());
        // An interrupted placement may have left this attempt's checkout. It never supplies
        // an opening snapshot: discard it safely and create the exact verified commit anew.
        if review.path.exists() {
            if !self.checkout_unused(run, &review.path).await? {
                return Err(CoreError::Busy(
                    "the previous review checkout is still occupied".into(),
                ));
            }
            ws.remove(&run.repo, &review.path, None).await?;
        }
        if let Err(err) = ws.create_review(&run.repo, &review).await {
            self.cleanup_review_checkout(run, &review.path).await;
            return Err(err);
        }
        let mut placement = task.clone();
        placement.report.reviewed_sha = Some(sha);
        placement.report.review_attempt = attempt;
        placement.report.review_workspace = Some(review.path.clone());
        let session = if fresh {
            SegmentSession::New
        } else {
            SegmentSession::Keep
        };
        if let Err(err) = self
            .take_self(
                run,
                &placement,
                &me,
                ClaimRole::Reviewer,
                restore,
                &SegmentPlan::new(session),
            )
            .await
        {
            self.cleanup_review_checkout(run, &review.path).await;
            return Err(err);
        }
        let reviewer = match self.store.get_agent(template).await {
            Ok(reviewer) => reviewer,
            Err(err) => {
                let _ = self
                    .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                    .await;
                return Err(err);
            }
        };
        task.reviewer_session = None;
        // A review that waited for its reviewer is open: what it said while waiting is stale.
        task.progress = None;
        task.reviewer = Some(reviewer.id);
        task.report.reviewed_sha = placement.report.reviewed_sha;
        task.report.review_attempt = attempt;
        task.report.review_workspace = placement.report.review_workspace;
        task.report.review = None;
        task.report.verdict = None;
        if let Err(err) = self.transition(task, TaskStatus::Reviewing).await {
            let _ = self
                .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                .await;
            return Err(err);
        }
        self.publish(EventKind::TaskReviewer {
            run_id: run.id,
            id: task.id,
            key: task.key.clone(),
            reviewer: reviewer.id,
        })
        .await;
        // A task that waited to be accepted is in review now: its notice no longer says so.
        self.settle_accept_notice(from, task, &format!("#{} is in review.", task.key))
            .await;
        let text = self.review_message(run, task, focus).await;
        self.relay_review(task, reviewer.id, from, text);
        Ok(reviewer)
    }

    /// The brief of a review round of `task`: the commit it reads (`reviewed_sha`),
    /// the round (`review_attempt`), the last round's findings with the worker's answers,
    /// and the task with its facts. Sent when the round opens, and again after a hub restart.
    pub(super) async fn review_message(
        &self,
        run: &Run,
        task: &Task,
        focus: Option<&str>,
    ) -> String {
        let focus = focus
            .map(|f| format!("{}\n\n", f.trim()))
            .unwrap_or_default();
        let before = crate::review::previous_round(&task.report);
        let sha = task.report.reviewed_sha.clone().unwrap_or_default();
        let mut review_brief = task.clone();
        review_brief.worktree = task.report.review_workspace.clone();
        let (base, _) = self
            .base_of(run, task)
            .await
            .unwrap_or_else(|_| (run.branch.clone(), run.repo.clone()));
        format!(
            "Review branch {} against {} (your independent checkout started at the verified commit; temporary changes stay here).\nreviewed_sha: {sha}\nreview_attempt: {}\n\n{focus}{}{}\n\n{}",
            task.branch.as_deref().unwrap_or("?"),
            base,
            task.report.review_attempt,
            brief::task(&review_brief),
            if before.is_empty() {
                String::new()
            } else {
                format!("\n\n{before}")
            },
            brief::facts(&review_brief)
        )
    }
}
