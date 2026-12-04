use crossagents_core::model::{FindingStatus, ReviewFinding, ReviewVerdict};
use crossagents_core::{AgentId, ClaimRole, CoreError, NoticeClass, Run, RunId, Task, TaskStatus};

use crate::brief;
use crate::engine::Orchestrator;
use crate::handoff::ReviewReturn;
use crate::verify::all_passed;
use crate::workspace::ReviewWorkspace;

use super::open::OpenReview;
use super::{Changes, checks_note, cut, finding_line};

pub(crate) struct ReturnWork<'a> {
    pub(crate) notes: &'a str,
    pub(crate) findings: &'a [ReviewFinding],
    pub(crate) from: AgentId,
    pub(crate) head: &'a str,
    pub(crate) decide: &'a str,
}

impl Orchestrator {
    /// person's own directory, what differs there now, since the run has no branch of its own. Read-only: the person's staging area is not the hub's, so the
    /// diff never stages an intent to add (`crate::inplace::diff`).
    pub async fn run_changes(&self, run: RunId) -> Result<Changes, CoreError> {
        let run = self.store.get_run(run).await?;
        let target = self.round_base(&run).await?.0;
        let checkout = self.integration_path(&run);
        let current = run.versioned() && checkout.exists()
            && (run.leads_in_place() || self.ws_for(&run).current_branch(&checkout).await? == run.branch);
        let diff = if current {
            crate::inplace::diff(&checkout, &target).await?
        } else {
            self.ws_for(&run)
                .branch_diff(&run.repo, &target, &run.branch)
                .await?
        };
        Ok(Changes::new(
            target,
            run.branch.clone(),
            diff,
        ))
    }

    /// A review that says changes are needed, on a task whose spec routes it to another
    /// teammate: `spec.on_reject` sends it to the step or
    /// teammate it names, with the reviewer's notes as what to fix. `Some(who)` when it went
    /// there. The task's own worker is not this path: [`Self::send_back_to_worker`] takes it.
    pub(crate) async fn review_sent_back(
        &self,
        run: &crossagents_core::Run,
        task: &mut Task,
        notes: &str,
        why: &str,
    ) -> Result<Option<String>, CoreError> {
        // Checked before anything changes: at the limit the work stays where it is.
        if self.reject_stopped(run, task).await? || !self.rejects_elsewhere(run, task).await? {
            return Ok(None);
        }
        // A new round: an older verification's report must not land on it.
        task.report.verification = None;
        task.attempts += 1;
        task.report.failure = None;
        task.report.rework.push(notes.trim().to_owned());
        self.send_back(run, task, notes, why).await
    }

    /// Sends a task that did not pass (its review asked for changes, or its checks failed) back
    /// along its route, the one path both take (spec 2, and brief/common's review loop):
    /// to its own worker, to the teammate `spec.on_reject` names, or to the lead when that
    /// route, or the return limit (`TaskSpec::max_returns`), has been used up. The task is
    /// `Passed` when this is called. The lead hears one quiet line `head` when it went back,
    /// and a decision (`decide`) when it did not.
    pub(crate) async fn return_work(
        &self,
        run: &Run,
        task: &mut Task,
        work: ReturnWork<'_>,
    ) -> Result<(), CoreError> {
        let ReturnWork {
            notes,
            findings,
            from,
            head,
            decide,
        } = work;
        let issuer = task.issuer_or(run.planner);
        match self.review_return(run, task).await? {
            ReviewReturn::Elsewhere => {
                // `spec.on_reject` names another teammate: it takes the work, as it always has. The
                // return is counted only when it goes: a route that refuses it (its own limit,
                // MAX_BOUNCES, or a route that names nothing) leaves the count as it was.
                task.report.review_returns += 1;
                let why = format!("sent back: {}", head.trim_end_matches('.'));
                match self.review_sent_back(run, task, notes, &why).await? {
                    Some(name) => {
                        self.notice(
                            issuer,
                            &format!("task:{}:review", task.id),
                            &format!("{head}; it went back to {name}."),
                            NoticeClass::Silent,
                        )
                        .await;
                    }
                    None => {
                        task.report.review_returns -= 1;
                        self.decide(
                            issuer,
                            task,
                            format!("{decide}. Its route could not take it. Decide: task_rework it, task_assign it, or task_accept it with a reason."),
                        )
                        .await;
                    }
                }
            }
            ReviewReturn::Stopped(target) => {
                self.decide(
                    issuer,
                    task,
                    format!("{decide}. It was sent back to {target} as often as it may; the hub stops here and it stays as it is. Decide: task_rework it, task_assign it elsewhere, or task_accept it with a reason."),
                )
                .await;
            }
            ReviewReturn::Own => {
                let limit = task.spec.max_returns();
                if task.report.review_returns >= limit || task.assignee.is_none() {
                    let why = if task.assignee.is_none() {
                        "it has no worker any more".to_owned()
                    } else {
                        format!("it has gone back to its worker {limit} times already")
                    };
                    self.decide(
                        issuer,
                        task,
                        format!("{decide}, and {why}. Decide: task_rework it, task_assign it, or task_accept it with a reason."),
                    )
                    .await;
                    return Ok(());
                }
                self.send_back_to_worker(run, task, notes, findings, from, head)
                    .await?;
            }
        }
        Ok(())
    }

    /// After a hub restart (`Orchestrator::resume`), a task that was waiting for a verdict or for
    /// acceptance is not left to wait unseen. A task in review gets its brief again, to its reviewer
    /// when that session is still there (a verdict for the same commit lands once; a repeat is
    /// refused); otherwise the lead decides. A task that waits to be accepted gets its notice again:
    /// the notice's topic replaces the old one, so nothing stacks up. A task whose notice already
    /// says what it needs (a failed check, a dispute, an open decision) is left as its notice says.
    pub(crate) async fn resume_waiting(&self, run: &Run, task: &mut Task) -> Result<(), CoreError> {
        let issuer = task.issuer_or(run.planner);
        match task.status {
            TaskStatus::Reviewing => {
                let reviewer = match task.reviewer {
                    Some(id) => self
                        .store
                        .get_agent(id)
                        .await
                        .ok()
                        .filter(|a| a.archived_at.is_none()),
                    None => None,
                };
                match reviewer {
                    Some(reviewer) => {
                        if let Err(err) = self.recover_review_checkout(run, task, reviewer.id).await
                        {
                            task.reviewer = None;
                            self.transition(task, TaskStatus::Passed).await?;
                            let _ = self
                                .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                                .await;
                            self.cleanup_closed_reviews(run).await;
                            self.decide(
                                issuer,
                                task,
                                format!("Review round {} of #{} could not recover its independent checkout: {err}. Request a new review or rework it.", task.report.review_attempt, task.key),
                            ).await;
                            return Ok(());
                        }
                        let text = self.review_message(run, task, None).await;
                        self.relay_review(task, reviewer.id, issuer, text);
                        self.notice(
                            issuer,
                            &format!("task:{}:review", task.id),
                            &format!(
                                "The hub restarted while review round {} of #{} was open: its brief went to {} again.",
                                task.report.review_attempt, task.key, reviewer.name
                            ),
                            NoticeClass::Silent,
                        )
                        .await;
                    }
                    None => {
                        task.reviewer = None;
                        self.transition(task, TaskStatus::Passed).await?;
                        let _ = self
                            .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
                            .await;
                        self.cleanup_closed_reviews(run).await;
                        self.decide(
                            issuer,
                            task,
                            format!(
                                "The hub restarted while review round {} of #{} was open, and its reviewer is gone. Decide: review_request it again, task_rework it, or accept it with force and a reason.",
                                task.report.review_attempt, task.key
                            ),
                        )
                        .await;
                    }
                }
            }
            TaskStatus::Passed => {
                let checks_failed =
                    !task.report.checks.is_empty() && !all_passed(&task.report.checks);
                let disputed = task
                    .report
                    .answers
                    .iter()
                    .any(|a| a.status == FindingStatus::Disputed);
                let reviewer_set = task.reviewer_template.or(run.config.reviewer).is_some();
                if task.report.failure.is_some()
                    || task.report.interrupted
                    || checks_failed
                    || disputed
                {
                    return Ok(());
                }
                if task.report.review_attempt == 0 {
                    if reviewer_set {
                        // Verified, but the hub stopped before its review was opened.
                        self.decide(
                            issuer,
                            task,
                            format!(
                                "#{} passed its checks, but its review was never opened (the hub restarted). Decide: review_request it, or accept it with force and a reason.",
                                task.key
                            ),
                        )
                        .await;
                    } else {
                        self.ready_to_accept(run, task, issuer).await;
                    }
                } else if task.report.verdict == Some(ReviewVerdict::Merge)
                    && task.report.reviewed_sha.is_some()
                    && task.report.reviewed_sha == task.report.verified_sha
                    && ReviewWorkspace::issued(&self.review_root(run), run, task).is_ok()
                {
                    self.ready_to_accept(run, task, issuer).await;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Queue only messages belonging to the still-open attempt. The run lock orders
    /// checkout rejoin and enqueue against a decision that retires this reviewer.
    pub(crate) fn relay_review(
        &self,
        task: &Task,
        reviewer: AgentId,
        issuer: AgentId,
        text: String,
    ) {
        let run_id = task.run_id;
        let task_id = task.id;
        let attempt = task.report.review_attempt;
        let sha = task.report.reviewed_sha.clone();
        let this = self.weak_self.clone();
        let envelope = self.relay_envelope(issuer, text);
        let handle = tokio::spawn(async move {
            let Some(this) = this.upgrade() else { return };
            let _guard = this.lock(run_id).await;
            let Ok(task) = this.store.get_task(task_id).await else {
                return;
            };
            if task.status != TaskStatus::Reviewing
                || task.reviewer != Some(reviewer)
                || task.report.review_attempt != attempt
                || task.report.reviewed_sha != sha
                || !this.store.claim_of(reviewer).await.is_ok_and(|claim| {
                    claim.is_some_and(|claim| {
                        claim.run_id == run_id
                            && claim.task_id == Some(task_id)
                            && claim.role == ClaimRole::Reviewer
                    })
                })
            {
                return;
            }
            let result = crate::claims::rejoin_segment(
                this.store.as_ref(),
                this.host.as_ref(),
                this.workspaces.as_ref(),
                &this.config.worktrees,
                reviewer,
            )
            .await;
            if let Err(err) = result {
                tracing::warn!(%reviewer, %task_id, error = %err, "cannot rejoin review checkout");
                return;
            }
            if let Err(err) = this.host.send_envelope(reviewer, envelope, false).await {
                tracing::warn!(%reviewer, %task_id, error = %err, "cannot deliver review message");
            }
        });
        self.track_relay(handle);
    }

    async fn recover_review_checkout(
        &self,
        run: &Run,
        task: &Task,
        reviewer: AgentId,
    ) -> Result<(), CoreError> {
        let review = ReviewWorkspace::issued(&self.review_root(run), run, task)?;
        if !self.store.claim_of(reviewer).await?.is_some_and(|claim| {
            claim.run_id == run.id
                && claim.task_id == Some(task.id)
                && claim.role == ClaimRole::Reviewer
        }) || task.report.verified_sha.as_ref() != Some(&review.sha)
            || !task.receipt_matches(&review.sha, task.reviewer_template.or(run.config.reviewer))
        {
            return Err(CoreError::Conflict(
                "review identity is no longer current".into(),
            ));
        }
        let ws = self.ws_for(run);
        if !review.path.exists() {
            ws.create_review(&run.repo, &review).await?;
        }
        ws.validate_review(&run.repo, &review).await?;
        crate::claims::rejoin_segment(
            self.store.as_ref(),
            self.host.as_ref(),
            ws,
            &self.config.worktrees,
            reviewer,
        )
        .await
    }

    /// Puts `text` on the accept notice of `task`, replacing the one it had (what the lead was
    /// asked to decide is no longer what is going on).
    pub(crate) async fn settle_accept_notice(&self, issuer: AgentId, task: &Task, text: &str) {
        self.notice(
            issuer,
            &format!("task:{}:accept", task.id),
            text,
            NoticeClass::Silent,
        )
        .await;
    }

    /// A decision the lead has to make about `task`, as a notice that wakes it at once.
    pub(super) async fn decide(&self, issuer: AgentId, task: &Task, line: String) {
        self.notice(
            issuer,
            &format!("task:{}:decide", task.id),
            &line,
            NoticeClass::Decide,
        )
        .await;
    }

    /// The first line of what the worker said, for a notice.
    fn summary_line(task: &Task) -> String {
        let summary = task.report.summary.as_deref().unwrap_or_default();
        let first = summary.trim().lines().next().unwrap_or_default();
        cut(first, 160)
    }

    /// What a verified report sets going (spec 1 and 2). A failing check goes to the lead to
    /// decide, as does a dispute. With a reviewer, the hub opens the review and the lead hears
    /// one quiet line. Without one, the task waits to be accepted and the lead gets the notice
    /// that says so. Errors are told to the lead, never lost: the report already stands.
    pub(crate) async fn after_verified(&self, run: &Run, task: &mut Task, _worker: AgentId) {
        let issuer = task.issuer_or(run.planner);
        if !task.report.checks.is_empty() && !all_passed(&task.report.checks) {
            // A failed check goes back to the worker like a review's change request: the same
            // route, the same return limit, and one quiet line to the lead (brief/common, the review loop).
            let failing = task
                .report
                .checks
                .iter()
                .find(|c| !c.passed())
                .map(|c| c.command.clone())
                .unwrap_or_default();
            let head = format!(
                "#{} did not pass its checks (`{}`)",
                task.key,
                cut(&failing, 120)
            );
            let decide = format!(
                "#{} did not pass its checks ({})",
                task.key,
                brief::checks(&task.report.checks)
            );
            let notes = checks_note(&task.report.checks);
            if let Err(err) = self
                .return_work(
                    run,
                    task,
                    ReturnWork {
                        notes: &notes,
                        findings: &[],
                        from: issuer,
                        head: &head,
                        decide: &decide,
                    },
                )
                .await
            {
                self.decide(
                    issuer,
                    task,
                    format!("{decide}, and it could not be sent back: {err}"),
                )
                .await;
            }
            return;
        }
        let disputed: Vec<String> = task
            .report
            .answers
            .iter()
            .filter(|a| a.status == FindingStatus::Disputed)
            .map(|a| {
                let title = task
                    .report
                    .findings
                    .iter()
                    .find(|f| f.id == a.id)
                    .map(|f| cut(&f.title, 80))
                    .unwrap_or_default();
                format!("{} {title} ({})", a.id, cut(&a.note, 160))
            })
            .collect();
        if !disputed.is_empty() {
            let line = format!(
                "#{}: the worker disputes {}. Decide which stands: task_rework (the finding stands), or task_accept with a reason (it does not).",
                task.key,
                disputed.join("; ")
            );
            self.decide(issuer, task, line).await;
            return;
        }
        if let Some(template) = task.reviewer_template.or(run.config.reviewer) {
            let fresh = task.reviewer_fresh;
            match self
                .open_review_locked(
                    run,
                    task,
                    OpenReview {
                        template,
                        fresh,
                        restore: false,
                        focus: None,
                        from: issuer,
                    },
                )
                .await
            {
                Ok(reviewer) => {
                    self.notice(
                        issuer,
                        &format!("task:{}:review", task.id),
                        &format!(
                            "#{} passed its checks; review round {} is with {} (the hub opened it).",
                            task.key, task.report.review_attempt, reviewer.name
                        ),
                        NoticeClass::Silent,
                    )
                    .await;
                }
                // The reviewer is busy with another task (or a person): the review waits for
                // it, and opens when it is free.
                Err(CoreError::Busy(why)) => self.review_waits(run, task, &why).await,
                Err(err) => {
                    let line = format!(
                        "#{} passed its checks, but its review could not be opened: {err}. Decide: review_request it with another reviewer, or task_accept it.",
                        task.key
                    );
                    self.decide(issuer, task, line).await;
                }
            }
            return;
        }
        self.ready_to_accept(run, task, issuer).await;
    }

    /// The notice that a task waits for its lead to accept it (spec 5): an Unblock when
    /// accepting it releases downstream work, otherwise a Batch. It is decision material: what
    /// it stands on, what accepting unlocks, the non-blocking findings registered, what is
    /// still blocking, and what the lead must decide.
    pub(crate) async fn ready_to_accept(&self, run: &Run, task: &Task, issuer: AgentId) {
        let tasks = self.store.list_tasks(run.id).await.unwrap_or_default();
        let merged = |key: &str| {
            tasks
                .iter()
                .any(|t| t.key == key && t.status == TaskStatus::Merged)
        };
        // What accepting it releases. A task that depends on nothing else still open is unlocked by
        // it; one that waits for another task says so, and is not unlocked.
        let mut unlocks: Vec<String> = Vec::new();
        let mut waits: Vec<String> = Vec::new();
        for t in tasks.iter().filter(|t| {
            t.id != task.id && !t.status.is_terminal() && t.depends_on.contains(&task.key)
        }) {
            let others: Vec<String> = t
                .depends_on
                .iter()
                .filter(|d| **d != task.key && !merged(d))
                .map(|d| format!("#{d}"))
                .collect();
            if others.is_empty() {
                unlocks.push(format!("#{}", t.key));
            } else {
                waits.push(format!("#{} still waits for {}", t.key, others.join(", ")));
            }
        }
        let next = crate::handoff::next_of(task).map(str::to_owned);
        let downstream = !unlocks.is_empty() || !waits.is_empty() || next.is_some();
        let class = if downstream {
            NoticeClass::Unblock
        } else {
            NoticeClass::Batch
        };
        let mut parts: Vec<String> = Vec::new();
        parts.push(if task.spec.acceptance.is_empty() {
            "no checks: accepting it takes force and a reason".into()
        } else if all_passed(&task.report.checks) {
            "checks passed".into()
        } else {
            "checks did not all pass: accepting it takes force and a reason".into()
        });
        let round = task.report.review_attempt;
        parts.push(if round == 0 {
            "no reviewer".into()
        } else if task.report.verdict == Some(ReviewVerdict::Merge)
            && task.report.reviewed_sha.is_some()
            && task.report.reviewed_sha == task.report.verified_sha
            && ReviewWorkspace::issued(&self.review_root(run), run, task).is_ok()
        {
            format!("review round {round} approved it")
        } else if task.report.verdict == Some(ReviewVerdict::Merge) {
            format!("review round {round} has no approval bound to the verified checkout")
        } else {
            let said = match task.report.verdict {
                Some(ReviewVerdict::MergeAfterFixes) => "merge after fixes",
                Some(ReviewVerdict::DoNotMerge) => "do not merge",
                _ => "no verdict",
            };
            format!("review round {round} did not approve it ({said})")
        });
        if !unlocks.is_empty() {
            parts.push(format!("accepting it unlocks {}", unlocks.join(", ")));
        }
        parts.extend(waits);
        if let Some(next) = next {
            parts.push(format!("spec.next takes it on to {next}"));
        }
        let mut line = format!(
            "#{} waits for your acceptance: {}.",
            task.key,
            parts.join("; ")
        );
        let blocking: Vec<String> = task
            .report
            .findings
            .iter()
            .filter(|f| f.blocking)
            .map(finding_line)
            .collect();
        if !blocking.is_empty() {
            line.push_str(&format!(
                " Blocking findings still open: {}.",
                blocking.join("; ")
            ));
        }
        let registered: Vec<String> = task
            .report
            .findings
            .iter()
            .filter(|f| !f.blocking)
            .map(finding_line)
            .collect();
        if !registered.is_empty() {
            line.push_str(&format!(
                " Non-blocking findings registered: {}.",
                registered.join("; ")
            ));
        }
        line.push_str(&format!(
            " Worker's word: {}. Decide: task_accept it, task_rework it, or task_drop it.",
            Self::summary_line(task)
        ));
        self.notice(issuer, &format!("task:{}:accept", task.id), &line, class)
            .await;
    }
}
