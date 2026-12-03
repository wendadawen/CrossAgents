//! Live execution is a read-only projection, independent of task and run lifecycle.
use std::collections::{BTreeMap, HashSet};

use crossagents_api_types::ExecutionActivity;
use crossagents_core::{
    AgentId, CoreError, DeliveryState, HumanItemKind, Run, RunStatus, Task, TaskId, TaskStatus,
};

use super::AppState;

pub(super) struct Execution {
    pub activity: Option<ExecutionActivity>,
    pub tasks: BTreeMap<TaskId, ExecutionActivity>,
}

impl AppState {
    pub(super) async fn execution(
        &self,
        run: &Run,
        tasks: &[Task],
    ) -> Result<Execution, CoreError> {
        use ExecutionActivity::*;
        let mut execution = Execution {
            activity: None,
            tasks: BTreeMap::new(),
        };
        if run.status.is_terminal() {
            return Ok(execution);
        }
        let participants: HashSet<AgentId> = std::iter::once(run.planner)
            .chain(
                tasks
                    .iter()
                    .filter(|task| !task.status.is_terminal())
                    .flat_map(|task| [task.assignee, task.reviewer].into_iter().flatten()),
            )
            .collect();
        let questions = self.store().list_human_items(true).await?;
        let waiting: HashSet<_> = questions
            .iter()
            .filter(|item| {
                item.kind == HumanItemKind::Question
                    && (item.run_id == Some(run.id)
                        || (item.run_id.is_none() && participants.contains(&item.from)))
            })
            .map(|item| item.from)
            .collect();
        let mut busy = HashSet::new();
        let mut busy_tasks = HashSet::new();
        let mut lead_available = false;
        for id in participants {
            let agent = match self.store().get_agent(id).await {
                Ok(agent) => agent,
                Err(CoreError::NotFound { .. }) => continue,
                Err(error) => return Err(error),
            };
            if agent.archived_at.is_some() {
                continue;
            }
            // Claims associate activity with the current task and exclude an agent that's
            // since moved to a different run, even if an old task still names it.
            let claim = self.store().claim_of(id).await?;
            if claim.as_ref().is_some_and(|claim| claim.run_id != run.id) {
                continue;
            }
            if id == run.planner {
                lead_available = true;
            }
            if !waiting.contains(&id) {
                let delivery = self.runtime.delivery_state(&agent).await;
                if matches!(
                    delivery.state,
                    DeliveryState::Turn | DeliveryState::Starting
                ) {
                    busy.insert(id);
                    if let Some(task) = claim.and_then(|claim| claim.task_id) {
                        busy_tasks.insert(task);
                    }
                }
            }
        }
        for task in tasks.iter().filter(|task| !task.status.is_terminal()) {
            let agent = if task.status == TaskStatus::Reviewing {
                task.reviewer
            } else {
                task.assignee
            };
            let activity = if agent.is_some_and(|id| waiting.contains(&id)) {
                Some(WaitingHuman)
            } else if task.status == TaskStatus::Verifying || busy_tasks.contains(&task.id) {
                Some(Working)
            } else if task.status == TaskStatus::Retrying {
                Some(Retrying)
            } else if matches!(
                task.status,
                TaskStatus::Running
                    | TaskStatus::Escalated
                    | TaskStatus::Reviewing
                    | TaskStatus::Stalled
            ) {
                Some(Stalled)
            } else {
                None
            };
            if let Some(activity) = activity {
                execution.tasks.insert(task.id, activity);
            }
        }
        let continuation = run.continuation.as_deref();
        let can_retry = lead_available
            && run
                .config
                .policy
                .continuation
                .as_ref()
                .is_some_and(|policy| {
                    policy.max_attempts > 0
                        && continuation.is_none_or(|state| {
                            !state.health.is_paused() && state.attempts < policy.max_attempts
                        })
                });
        execution.activity = Some(
            if matches!(run.status, RunStatus::Paused | RunStatus::AwaitingApproval) {
                WaitingHuman
            } else if busy.contains(&run.planner)
                || execution
                    .tasks
                    .values()
                    .any(|activity| *activity == Working)
            {
                Working
            } else if !waiting.is_empty()
                || (run.is_waiting_for_user() && tasks.iter().all(|task| task.status.is_terminal()))
            {
                WaitingHuman
            } else if can_retry
                || execution
                    .tasks
                    .values()
                    .any(|activity| *activity == Retrying)
            {
                Retrying
            } else {
                Stalled
            },
        );
        Ok(execution)
    }
}
