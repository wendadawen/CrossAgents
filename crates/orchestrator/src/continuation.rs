//! Opt-in, bounded run supervision. Observe durable facts, then ask the lead to decide.
//! Never replay commands, accept work, answer questions or bypass landing checks here.

use chrono::{Duration, Utc};
use crossagents_core::notify::ContinuationIntent;
use crossagents_core::policy::{ContinuationPolicyUpdate, RunPolicyUpdate};
use crossagents_core::{
    Agent, AgentId, AgentStatus, ContinuationState, CoreError, EventKind, HumanItem, HumanItemKind,
    HumanItemStatus, Run, RunId, RunStatus, TaskStatus,
};

use crate::{Orchestrator, host::ContinuationDecision};

mod wait;

/// One observation of a run.
struct Step {
    phase: &'static str,
    next_step: String,
    /// Whether this observation may wake the lead once the persisted interval allows.
    eligible: bool,
}

impl Orchestrator {
    /// Commits a caller's explicit continuation decision under its existing run lock.
    async fn commit_continuation(&self, run: &Run) -> Result<(), CoreError> {
        self.host
            .commit_continuation(ContinuationDecision::new(self.store.as_ref(), run))
            .await
    }

    /// Apply the person's policy change, serialized with continuation and turn admission.
    pub async fn update_run_policy(
        &self,
        id: RunId,
        update: RunPolicyUpdate,
    ) -> Result<(), CoreError> {
        // Under the run's lock, as the continuation clock reads and writes the same record: a
        // pass that read the run before this write wrote its copy back after it, and the person's
        // change (a new cap) was silently gone.
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if let Some(plan_approval) = update.plan_approval {
            // As approving a plan settles it (the GUI's plan card did the same): a run that starts
            // by itself does not leave questions waiting on a person who said not to wait.
            run.config.policy.plan_approval = plan_approval;
            run.config.policy.human_ask = match plan_approval {
                crossagents_core::PlanApproval::Auto => crossagents_core::AskPolicy::Timeout,
                crossagents_core::PlanApproval::Required => crossagents_core::AskPolicy::Allow,
            };
        }
        if let Some(land) = update.land {
            run.config.policy.land = land;
        }
        if let Some(continuation) = update.continuation {
            match continuation {
                ContinuationPolicyUpdate::Enabled {
                    max_attempts,
                    interval_seconds,
                } => {
                    // Kept as a value and edited field by field: a limit the request does not
                    // mention keeps what the run had (or the default when it had no policy), and a
                    // limit added to the policy later does not have to be named here.
                    let mut policy = run.config.policy.continuation.take().unwrap_or_default();
                    if let Some(max_attempts) = max_attempts {
                        policy.max_attempts = max_attempts;
                    }
                    if let Some(interval_seconds) = interval_seconds {
                        policy.interval_seconds = interval_seconds;
                    }
                    run.config.policy.continuation = Some(policy);
                    if let Some(state) = run.continuation.as_mut()
                        && !state.is_waiting_for_user()
                        && state.health.is_paused()
                    {
                        state.phase = "automation_paused".into();
                        state.next_step = state.health.pause_reason.clone().unwrap_or_default();
                    }
                }
                ContinuationPolicyUpdate::Disabled => {
                    // Turning off wakeups withdraws their reservation, but keeps the wait and
                    // breaker history. Only an explicit reset_attempts re-arms a tripped breaker.
                    run.config.policy.continuation = None;
                    if let Some(state) = run.continuation.as_mut() {
                        state.next_at = None;
                        state.last_attempt_at = None;
                        if !state.is_waiting_for_user() {
                            state.phase = "disabled".into();
                            state.next_step.clear();
                        }
                    }
                }
            }
        }
        if update.reset_attempts
            && let Some(mut continuation) = run.continuation.take()
        {
            // A fresh allowance: the cap is counted from zero, and the fact that the person
            // was told the old one ran out is forgotten, so the next exhaustion tells again.
            continuation.attempts = 0;
            continuation.exhausted_notified = false;
            // Re-arming also lifts a pause the automation breaker set: the person has looked at
            // the failing stretch and asked for it to run again, so the counts start over.
            continuation.health = Default::default();
            // The clock arms the next wakeup from the interval it reads; it does not fire
            // one immediately.
            continuation.next_at = None;
            continuation.last_attempt_at = None;
            run.continuation = Some(continuation);
        }
        run.updated_at = Utc::now();
        self.commit_continuation(&run).await?;
        if let Some(continuation) = run.continuation.as_deref()
            && let Err(error) = self
                .bus
                .publish(EventKind::RunContinuationChanged {
                    id,
                    state: continuation.clone(),
                })
                .await
        {
            tracing::error!(%error, run = %id, "cannot publish a policy change");
        }
        Ok(())
    }

    /// Called every few ticks by the hub clock. Each run is isolated: an error
    /// reading or delivering one run must not prevent supervision of another.
    pub async fn continue_runs(&self) {
        let runs = match self.store.list_runs().await {
            Ok(runs) => runs,
            Err(error) => {
                tracing::warn!(%error, "cannot list runs for continuation");
                return;
            }
        };
        for run in runs {
            if run.config.policy.continuation.is_none() && !run.is_waiting_for_user() {
                continue;
            }
            if let Err(error) = self.continue_run(run.id, true).await {
                tracing::warn!(%error, run = %run.id, "cannot continue run");
            }
        }
    }

    /// The lead's turn ended: rewrite the checkpoint from the facts as they are now.
    ///
    /// The clock wrote "working" while the lead was in the turn a wakeup bought, with nothing
    /// due; a restart derives "continue" (or another settled phase) and reserves the next
    /// wakeup afresh, so the run read differently before and after a restart. Doing the same
    /// observation here, as soon as the agent is idle, keeps the two the same without waiting
    /// for the next tick.
    ///
    /// Nothing is woken and no attempt is counted ([`Self::continue_run`] with `deliver`
    /// false): the lead has just finished the turn, and a due time that passed during it is
    /// left due for the clock to deliver.
    pub(crate) async fn settle_continuation(&self, lead: AgentId) {
        let runs = match self.store.list_runs().await {
            Ok(runs) => runs,
            Err(error) => {
                tracing::warn!(%error, "cannot list runs to settle a continuation");
                return;
            }
        };
        for run in runs {
            if run.planner != lead || run.continuation.is_none() {
                continue;
            }
            if let Err(error) = self.continue_run(run.id, false).await {
                tracing::warn!(%error, run = %run.id, "cannot settle the run's continuation");
            }
        }
    }

    /// The agent, when it counts as busy: its turn is starting or running, or the host holds
    /// queued messages for it. This says a process holds the agent, nothing about whether it
    /// is getting anywhere.
    async fn continuation_busy(&self, id: AgentId) -> Result<Option<Agent>, CoreError> {
        let agent = self.store.get_agent(id).await?;
        let busy = matches!(agent.status, AgentStatus::Running | AgentStatus::Starting)
            || self.host.is_busy(id).await;
        Ok(busy.then_some(agent))
    }

    async fn continuation_step(&self, run: &Run) -> Result<Step, CoreError> {
        let waiting = |phase, reason: String| Step {
            phase,
            next_step: reason,
            eligible: false,
        };
        if run.status.is_terminal() {
            return Ok(waiting("ended", "Run ended; no further wakeups.".into()));
        }
        if run.status == RunStatus::Paused {
            return Ok(waiting(
                "paused",
                run.note.clone().unwrap_or_else(|| "Run paused.".into()),
            ));
        }
        if run.status == RunStatus::AwaitingApproval {
            return Ok(waiting(
                "waiting_approval",
                "Wait for the person to approve the plan.".into(),
            ));
        }
        let lead = self.store.get_agent(run.planner).await?;
        if lead.archived_at.is_some() {
            return Ok(waiting(
                "unavailable",
                "The lead is archived; restore it before continuing.".into(),
            ));
        }
        if self
            .human_items(true)
            .await?
            .iter()
            .any(|item| item.run_id == Some(run.id) && item.kind == HumanItemKind::Question)
        {
            return Ok(waiting(
                "waiting_human",
                "Wait for the open human question or approval.".into(),
            ));
        }
        if self.continuation_busy(run.planner).await?.is_some() {
            return Ok(Step {
                phase: "working",
                next_step: "The lead has a turn or queued messages; wait for it.".into(),
                eligible: false,
            });
        }
        let tasks = self.store.list_tasks(run.id).await?;
        // A restarted hub can mark an adopted worker stalled. Its actual running turn
        // still wins over that label. Never use silence or elapsed time to interrupt it.
        for task in tasks.iter().filter(|task| !task.status.is_terminal()) {
            for agent in [task.assignee, task.reviewer].into_iter().flatten() {
                if self.continuation_busy(agent).await?.is_some() {
                    return Ok(Step {
                        phase: "waiting_tasks",
                        next_step: format!(
                            "Wait for #{} and its dependents; an agent is working or has queued messages.",
                            task.key
                        ),
                        eligible: false,
                    });
                }
            }
            if task.status == TaskStatus::Verifying {
                return Ok(Step {
                    phase: "waiting_checks",
                    next_step: format!("Wait for #{} verification.", task.key),
                    eligible: false,
                });
            }
        }
        if !tasks.is_empty() && tasks.iter().all(|task| task.status.is_terminal()) {
            return Ok(Step {
                phase: "finalize",
                next_step: "All tasks ended. Check the original request, failed/cancelled tasks and integration results. Repair missing work if needed; only then run the project checks and finish/land as policy permits.".into(),
                eligible: true,
            });
        }
        if tasks.is_empty() {
            return Ok(Step {
                phase: "continue",
                next_step: "No task is executing. Inspect the run checkout and original request; continue implementation or verify and finish. Do not treat a completed turn as a completed request.".into(),
                eligible: true,
            });
        }
        Ok(Step {
            phase: "recover",
            next_step: "No task agent is executing. Inspect task reports, questions, dependencies, diffs and check results; answer worker questions, recover stalled work, review completed work or repair failures. Do not blindly replay commands.".into(),
            eligible: true,
        })
    }

    /// A notice for the person about the run, through the existing human-item channel.
    /// Callers persist the flag that makes this the only time a fact is reported before
    /// calling, so a duplicate is never made even if the hub stops right after.
    async fn continuation_notice(&self, run: &Run, text: String) -> Result<(), CoreError> {
        let item = HumanItem {
            id: format!("n-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]),
            detail: None,
            kind: HumanItemKind::Notice,
            from: run.planner,
            run_id: Some(run.id),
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
        self.store.put_human_item(&item).await?;
        self.publish(EventKind::HumanAsked { item }).await;
        Ok(())
    }

    async fn continue_run(&self, id: RunId, deliver: bool) -> Result<(), CoreError> {
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        // A discussion wait is a persisted decision, not a clock observation. Normal
        // conversation turns ending do not re-arm the run. If a task was reopened elsewhere,
        // its existing execution and recovery semantics take precedence.
        if run.is_waiting_for_user() {
            if self.store.list_tasks(id).await?.iter().all(|task| task.status.is_terminal()) {
                return Ok(());
            }
            self.resume_user_wait_locked(&mut run).await?;
        }
        let Some(policy) = run.config.policy.continuation.clone() else {
            return Ok(());
        };
        // The automation breaker stopped these wakeups: only a
        // person re-arming the run (`reset_attempts`, which clears the health) starts them again.
        if run
            .continuation
            .as_deref()
            .is_some_and(|state| state.health.is_paused())
        {
            return Ok(());
        }
        let now = Utc::now();
        let step = self.continuation_step(&run).await?;
        let observed_phase = step.phase;
        let old = run.continuation.as_deref().cloned();
        let mut state = old.clone().unwrap_or_else(|| ContinuationState::new(run.planner));
        state.owner = run.planner;
        let changed_phase = state.phase != step.phase;
        state.phase = step.phase.into();
        let next_step = step.next_step;
        let eligible = step.eligible;
        state.next_step = next_step;
        let interval = Duration::seconds(i64::from(policy.interval_seconds.max(1)));
        let mut wake = false;
        let mut tell_exhausted = false;
        if !eligible {
            state.next_at = None;
        } else if state.attempts >= policy.max_attempts {
            state.phase = "exhausted".into();
            state.next_step = format!(
                "Automatic continuation limit ({}) reached. A person must inspect the run or send the lead further instructions. {}",
                policy.max_attempts, state.next_step
            );
            state.next_at = None;
            // The flag lives in the run record, not in this process: the clock revisits this
            // branch every few seconds and a restarted hub reads the flag straight back from
            // the run JSON, so one exhaustion tells the person exactly once either way.
            if !state.exhausted_notified {
                state.exhausted_notified = true;
                tell_exhausted = true;
            }
        } else {
            // Below the cap again: a person re-armed the run (attempts back to zero, or a
            // larger cap). The next exhaustion is a new fact and will notify again; the
            // policy-update path only has to reset `attempts` and this flag clears itself.
            state.exhausted_notified = false;
            if changed_phase || state.next_at.is_none() {
                state.next_at = Some(now + interval);
            }
            if deliver && state.next_at.is_some_and(|at| at <= now) {
                state.attempts += 1;
                state.last_attempt_at = Some(now);
                state.next_at = Some(now + interval);
                state.delivery_error = None;
                wake = true;
            }
        }
        if old.as_ref() != Some(&state) {
            run.continuation = Some(Box::new(state.clone()));
            self.store.update_run(&run).await?;
            self.publish(EventKind::RunContinuationChanged {
                id,
                state: state.clone(),
            })
            .await;
        }
        if tell_exhausted {
            // The flag was persisted just above, before anything reached the person: a crash
            // here can lose this notice, but no restart can produce a second one.
            let text = format!(
                "「{}」（run {}）的自动持续推进已用尽：已唤醒 {}/{} 次，停在 {} 阶段，需要人处理。\n下一步建议：{}",
                run.title,
                run.id,
                state.attempts,
                policy.max_attempts,
                observed_phase,
                state.next_step
            );
            self.continuation_notice(&run, text).await?;
        }
        if wake {
            // Reserve durably before delivery, under the run lock. A crash can lose one
            // attempt but cannot reset the cap or immediately replay it on restart.
            let line = format!(
                "Run continuation {}/{}: {} First re-read run/task state and the checkout. Respect pending human decisions, project checks and landing permissions. Report a concrete next step or complete the run only when verified.",
                state.attempts, policy.max_attempts, state.next_step
            );
            let delivered = self
                .host
                .notify_continuation(
                    ContinuationIntent {
                        run: run.id,
                        owner: run.planner,
                        version: now,
                    },
                    &line,
                )
                .await;
            // Every wakeup is a run of this automation; the breaker counts it whichever way it
            // went. A pause is written with the rest before anyone is told.
            let tripped = crate::breaker::record(&mut state.health, now, delivered.is_ok());
            if let Some(reason) = &tripped {
                state.phase = "automation_paused".into();
                state.next_step = format!(
                    "Automatic continuation paused itself ({reason}). A person must inspect the run and re-enable it."
                );
                state.next_at = None;
            }
            if let Err(error) = delivered {
                let reason = error.to_string();
                state.delivery_error = Some(reason.clone());
                let first_failure = !state.delivery_error_notified;
                state.delivery_error_notified = true;
                run.continuation = Some(Box::new(state.clone()));
                self.store.update_run(&run).await?;
                self.publish(EventKind::RunContinuationChanged {
                    id,
                    state: state.clone(),
                })
                .await;
                if first_failure {
                    // One notice per streak of failures, on the same persisted flag rule; the
                    // next successful delivery clears it and lets a later failure tell again.
                    let text = format!(
                        "「{}」（run {}）的持续推进唤醒没有送达主导：{}。这次额度已扣除，之后会按间隔重试；连续失败只通知这一次。",
                        run.title, run.id, reason
                    );
                    if let Err(notice) = self.continuation_notice(&run, text).await {
                        tracing::warn!(%notice, run = %id, "cannot report a failed continuation delivery");
                    }
                }
                if let Some(reason) = tripped {
                    self.report_automation_pause(&run, &state, &reason).await?;
                }
                return Err(error);
            }
            // Every successful delivery is also a sample in the breaker's persisted history.
            state.delivery_error_notified = false;
            run.continuation = Some(Box::new(state.clone()));
            self.store.update_run(&run).await?;
            self.publish(EventKind::RunContinuationChanged {
                id,
                state: state.clone(),
            })
            .await;
            if let Some(reason) = tripped {
                self.report_automation_pause(&run, &state, &reason).await?;
            }
        }
        Ok(())
    }

    /// Tells the person that the continuation stopped itself, once: the pause is already in the
    /// run record, so a restart reads it back and never reports it again.
    async fn report_automation_pause(
        &self,
        run: &Run,
        state: &ContinuationState,
        reason: &str,
    ) -> Result<(), CoreError> {
        let (total, failed) = crate::breaker::counts(&state.health, Utc::now());
        let text = format!(
            "「{}」（run {}）的自动持续推进已自动暂停：{}（7 天内运行 {} 次，失败 {} 次，失败率 ≥90%）。多半是主导长期叫不醒或账号额度用尽；检查账号和 run 状态后，用人用 run policy 的 reset_attempts 重新放开，才会继续。",
            run.title, run.id, reason, total, failed
        );
        self.continuation_notice(run, text).await
    }
}
