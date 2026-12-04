use chrono::{Duration, Utc};
use crossagents_core::{
    Agent, ContinuationState, CoreError, EventKind, HumanItemKind, Run, RunStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Orchestrator, tools::args};

impl Orchestrator {
    async fn wait_run_of(&self, caller: &Agent) -> Result<Run, CoreError> {
        match self.run_of(caller.id).await? {
            Some((run, _)) if run.planner == caller.id && !run.status.is_terminal() => Ok(run),
            _ => Err(CoreError::Conflict("you lead no open round".into())),
        }
    }

    pub(crate) async fn run_wait_tool(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            reason: String,
        }
        let a: A = args(input)?;
        let reason = a.reason.trim();
        if reason.is_empty() {
            return Err(CoreError::Conflict(
                "give the person's reason for keeping the round open".into(),
            ));
        }
        let id = self.wait_run_of(caller).await?.id;
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if !matches!(run.status, RunStatus::Planning | RunStatus::Running)
            || run.planner != caller.id
        {
            return Err(CoreError::Conflict("the round is not open for discussion".into()));
        }
        if self.store.list_tasks(id).await?.iter().any(|task| !task.status.is_terminal()) {
            return Err(CoreError::Conflict(
                "settle open tasks before waiting for further instructions".into(),
            ));
        }
        if run.is_waiting_for_user()
            && run.continuation.as_deref().is_some_and(|state| state.next_step == reason)
        {
            self.commit_continuation(&run).await?;
            return Ok(json!({ "waiting_for_user": true, "reason": reason }));
        }
        if self
            .human_items(true)
            .await?
            .iter()
            .any(|item| item.run_id == Some(id) && item.kind == HumanItemKind::Question)
        {
            return Err(CoreError::Conflict(
                "the round already has an open human question".into(),
            ));
        }
        let mut state = run.continuation.as_deref().cloned()
            .unwrap_or_else(|| ContinuationState::new(run.planner));
        state.wait_for_user(reason.into());
        state.last_attempt_at = None;
        self.record_wait_transition(&mut run, state).await?;
        Ok(json!({ "waiting_for_user": true, "reason": reason }))
    }

    pub(crate) async fn run_resume_tool(&self, caller: &Agent) -> Result<Value, CoreError> {
        let id = self.wait_run_of(caller).await?.id;
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if run.planner != caller.id || run.status.is_terminal() {
            return Err(CoreError::Conflict("you lead no open round".into()));
        }
        self.resume_user_wait_locked(&mut run).await?;
        Ok(json!({ "waiting_for_user": false }))
    }

    /// Called under the run's lock, before new work or landing/closing begins. A fresh
    /// allowance belongs to the next explicit instruction; a tripped breaker still belongs
    /// to the person to reset. Repeated calls do not reset either.
    pub(crate) async fn resume_user_wait_locked(&self, run: &mut Run) -> Result<(), CoreError> {
        if !run.is_waiting_for_user() {
            return Ok(());
        }
        let Some(mut state) = run.continuation.as_deref().cloned() else {
            return Ok(());
        };
        state.attempts = 0;
        state.exhausted_notified = false;
        state.next_at = None;
        state.last_attempt_at = None;
        if run.config.policy.continuation.is_none() {
            state.phase = "disabled".into();
            state.next_step.clear();
        } else if state.health.is_paused() {
            state.phase = "automation_paused".into();
            state.next_step = state.health.pause_reason.clone().unwrap_or_default();
        } else if let Some(policy) = &run.config.policy.continuation {
            let step = self.continuation_step(run).await?;
            state.phase = step.phase.into();
            state.next_step = step.next_step;
            if step.eligible && policy.max_attempts > 0 {
                let interval = Duration::seconds(i64::from(policy.interval_seconds.max(1)));
                state.next_at = Some(Utc::now() + interval);
            }
        }
        self.record_wait_transition(run, state).await
    }

    async fn record_wait_transition(
        &self,
        run: &mut Run,
        state: ContinuationState,
    ) -> Result<(), CoreError> {
        let changed = run.continuation.as_deref() != Some(&state);
        if changed {
            run.continuation = Some(Box::new(state.clone()));
            run.updated_at = Utc::now();
        }
        self.commit_continuation(run).await?;
        if changed {
            self.publish(EventKind::RunContinuationChanged { id: run.id, state })
                .await;
        }
        Ok(())
    }
}
