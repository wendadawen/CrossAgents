use crossagents_core::model::ReviewFinding;
use crossagents_core::{
    Agent, AgentId, ClaimRole, CoreError, Handoff, HandoffOutcome, NoticeClass, Run, Task, TaskId,
    TaskStatus,
};

use crate::brief;
use crate::engine::Orchestrator;
use crate::workspace::ReviewWorkspace;

use super::{
    Submission, effective_verdict, findings_for_worker, not_open, number_findings, review_notes,
    same_commit, severity_name, sorted_findings,
};

impl Orchestrator {
    pub(crate) async fn review(
        &self,
        caller: &Agent,
        id: TaskId,
        submission: Submission,
    ) -> Result<(), CoreError> {
        // Pure checks first: a call that contradicts itself is refused before anything is read.
        let verdict =
            effective_verdict(submission.approve, submission.verdict, &submission.findings)?;
        let (run, _) = self.task_of(id).await?;
        let _guard = self.lock(run.id).await;
        let run = self.store.get_run(run.id).await?;
        let mut task = self.store.get_task(id).await?;
        if task.status != TaskStatus::Reviewing || task.reviewer != Some(caller.id) {
            return Err(CoreError::Conflict(not_open(&task)));
        }
        // A commit alone cannot distinguish two reviews of the same code under different
        // contracts. The verdict must identify the open round and its commit.
        if submission.review_attempt == 0 || submission.review_attempt != task.report.review_attempt
        {
            return Err(CoreError::Conflict(format!(
                "review attempt {} is stale: #{} is in review_attempt {}. Submit the reviewed_sha and review_attempt from the current review brief; nothing changed.",
                submission.review_attempt, task.key, task.report.review_attempt
            )));
        }
        let current = task.report.reviewed_sha.clone().unwrap_or_default();
        let Some(sha) = submission
            .reviewed_sha
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(CoreError::Conflict(format!(
                "say which commit you reviewed: pass reviewed_sha, the one your brief names ({}). A verdict without it cannot be bound to review round {} of #{}; nothing changed.",
                current, task.report.review_attempt, task.key
            )));
        };
        if !same_commit(sha, &current) {
            return Err(CoreError::Conflict(format!(
                "your review is of commit {}, but review round {} of #{} is of {}: the task changed since, so this review is stale and nothing changed. Review the commit the brief names.",
                sha, task.report.review_attempt, task.key, current
            )));
        }
        if run.versioned()
            && (task.report.verified_sha.as_deref() != Some(current.as_str())
                || task.report.interrupted
                || !task.receipt_matches(&current, task.reviewer_template.or(run.config.reviewer)))
        {
            return Err(CoreError::Conflict(
                "the review's verification receipt is stale; nothing changed".into(),
            ));
        }
        let review = ReviewWorkspace::issued(&self.review_root(&run), &run, &task)?;
        let claim = self.store.claim_of(caller.id).await?;
        if !claim.is_some_and(|claim| {
            claim.run_id == run.id
                && claim.task_id == Some(task.id)
                && claim.role == ClaimRole::Reviewer
        }) || self.store.get_agent(caller.id).await?.cwd != review.path
        {
            return Err(CoreError::Conflict(
                "the reviewer is not in this attempt's checkout".into(),
            ));
        }
        self.ws_for(&run)
            .validate_review(&run.repo, &review)
            .await?;
        let mut findings = submission.findings;
        let previous = task.report.findings.clone();
        number_findings(&mut findings, &previous, &mut task.report.finding_seq);
        let findings = sorted_findings(&findings);
        let notes = review_notes(
            &submission.notes,
            &findings,
            submission
                .verdict
                .or((!findings.is_empty()).then_some(verdict)),
        );
        let issuer = task.issuer_or(run.planner);
        task.report.findings = findings.clone();
        task.report.verdict = Some(verdict);
        task.report.review = Some(notes.clone());
        // Persist the verdict before releasing the review's checkout. A restart after this
        // transition can clean the retired checkout without reopening the accepted attempt.
        task.reviewer = None;
        self.transition(&mut task, TaskStatus::Passed).await?;
        let _ = self
            .let_go_task(run.id, task.id, Some(ClaimRole::Reviewer))
            .await;
        if submission.approve {
            self.ready_to_accept(&run, &task, issuer).await;
            return Ok(());
        }
        // Changes are needed: the work goes back along its route, as a failed check does.
        // The task is Passed while the route decides.
        let head = format!(
            "Review of #{} (round {}): changes needed ({})",
            task.key,
            task.report.review_attempt,
            findings
                .iter()
                .map(|f| format!("{} {}", f.id, severity_name(f.severity)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let decide = format!("#{}'s review asks for changes", task.key);
        // The task is recorded as passed with its verdict already; a return that fails must still
        // reach the lead, as a decision, rather than leave the task waiting unseen.
        if let Err(err) = self
            .return_work(
                &run,
                &mut task,
                crate::review::ReturnWork {
                    notes: &notes,
                    findings: &findings,
                    from: caller.id,
                    head: &head,
                    decide: &decide,
                },
            )
            .await
        {
            self.decide(
                issuer,
                &task,
                format!(
                    "{decide}, but it could not be sent back: {err}. Decide: task_rework it, task_assign it, or task_accept it with a reason."
                ),
            )
            .await;
        }
        Ok(())
    }

    /// Sends a reviewed task back to the worker that made the work, the way `task_rework`
    /// does: the same worker, in its own segment (a new session when that one is gone, said in the lead's
    /// line), one more attempt, the old checks cleared, and the findings with their numbers as
    /// its next turn. The lead hears one quiet line.
    pub(super) async fn send_back_to_worker(
        &self,
        run: &Run,
        task: &mut Task,
        notes: &str,
        findings: &[ReviewFinding],
        from: AgentId,
        head: &str,
    ) -> Result<(), CoreError> {
        let issuer = task.issuer_or(run.planner);
        let Some(old) = task.assignee else {
            return Err(CoreError::Conflict(format!(
                "#{} has no worker to send it back to",
                task.key
            )));
        };
        let (alive, old_name) = match self.store.get_agent(old).await {
            Ok(agent) => (agent.archived_at.is_none(), agent.name),
            Err(_) => (false, String::new()),
        };
        let mut fresh_note = None;
        let worker = if alive {
            old
        } else {
            // The session is gone: the teammate it was for takes it over, in a new session in
            // the same worktree.
            let template = task.worker_template.unwrap_or(old);
            let me = self.store.get_agent(template).await?;
            self.take_self(
                run,
                task,
                &me,
                ClaimRole::Worker,
                false,
                &crossagents_core::SegmentPlan::new(crossagents_core::SegmentSession::New),
            )
            .await?;
            let _ = self.let_go(run.id, old).await;
            task.assignee = Some(template);
            task.worker_template = Some(template);
            task.worker_fresh = true;
            task.worker_restore = false;
            task.worker_session = None;
            fresh_note = Some(format!(
                "its worker session was gone, so {} took it over in a new session",
                me.name
            ));
            template
        };
        let name = if alive {
            old_name
        } else {
            self.store
                .get_agent(worker)
                .await
                .map(|a| a.name)
                .unwrap_or_default()
        };
        Handoff::end(&mut task.handoffs, Some(old), HandoffOutcome::Reworked);
        task.attempts += 1;
        task.report.verification = None;
        task.report.checks.clear();
        task.report.diff_stat = None;
        task.report.verified_sha = None;
        task.report.unchecked = false;
        task.report.interrupted = false;
        task.report.forced = None;
        task.report.failure = None;
        task.report.review_returns += 1;
        task.report.rework.push(notes.trim().to_owned());
        self.transition(task, TaskStatus::Running).await?;
        let mut text = String::new();
        text.push_str(notes.trim());
        text.push_str("\n\n");
        if !findings.is_empty() {
            text.push_str(&findings_for_worker(findings));
            text.push('\n');
        }
        if fresh_note.is_some() {
            text.push('\n');
            text.push_str(&brief::task(task));
        }
        text.push_str(&format!(
            "\n---\nrework of task #{}\ntask_id: {}\nattempt: {}",
            task.key, task.id, task.attempts
        ));
        let envelope = self.relay_envelope(from, text);
        crate::attempts::begin(task, Some(worker), Some(envelope.id));
        self.store_task(task).await?;
        if fresh_note.is_some() {
            // A new session already: it starts from the task's brief above.
            self.send_in_background(worker, envelope);
        } else {
            self.send_rework(run, task, worker, envelope, true).await;
        }
        let mut line = format!("{head}; it went back to {name}.");
        if let Some(note) = fresh_note {
            line.push(' ');
            line.push_str(&note);
            line.push('.');
        }
        self.notice(
            issuer,
            &format!("task:{}:review", task.id),
            &line,
            NoticeClass::Silent,
        )
        .await;
        Ok(())
    }
}

fn verdict_reminder(task: &Task) -> String {
    format!(
        "Your turn reviewing {} ended without a verdict, and the review is still yours. Give it with the tool now: call review_submit once (approve, verdict, findings, reviewed_sha and review_attempt). Do not wait for a background command or a Monitor notification: a notification cannot wake a turn that has ended. Run what you need in the foreground, within this turn. If this turn also ends without a verdict, the task's lead is told.
reviewed_sha: {}
review_attempt: {}",
        brief::task_ref(task),
        task.report.reviewed_sha.as_deref().unwrap_or_default(),
        task.report.review_attempt
    )
}

impl Orchestrator {
    /// A reviewer's turn ended while the task is still `Reviewing`. `true` when the hub
    /// handled it without the lead: a turn cut short by a message that waits for the reviewer
    /// (its next turn carries on), or the first empty turn of this review, which is reminded
    /// to give its verdict with the tool. `false` when the lead should hear of it (a second
    /// empty turn, or a cancelled one with nothing waiting).
    pub(crate) async fn review_turn_ended(
        &self,
        task: &Task,
        reviewer: AgentId,
        issuer: AgentId,
        cancelled: bool,
    ) -> bool {
        if cancelled {
            return self.host.has_queued(reviewer).await;
        }
        let key = (task.id, reviewer, task.report.review_attempt);
        if !crate::engine::lock_unpoisoned(&self.review_reminders).insert(key) {
            return false;
        }
        self.relay_review(task, reviewer, issuer, verdict_reminder(task));
        true
    }
}
