use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, CoreError, Run, Task, TaskId, TaskReport, TaskStatus,
};
use serde_json::{Value, json};

use crate::brief;
use crate::engine::Orchestrator;

use super::{Target, free_key, next_of, on_reject_of};

impl Orchestrator {
    pub(crate) async fn handoff_preview(&self, run: &Run, task: &Task) -> Result<Value, CoreError> {
        let tasks = self.store.list_tasks(run.id).await?;
        let mut out = json!({
            "task": format!("#{}", task.key),
            "status": task.status,
            "next": Value::Null,
            "on_reject": Value::Null,
        });
        match next_of(task) {
            Some(raw) => {
                out["next"] = match Target::of(raw, &tasks) {
                    Some(target) => self.next_preview(run, task, &target, &tasks).await,
                    None => json!({ "name": raw, "note": "empty" }),
                };
            }
            None => {
                out["note"] = json!(format!(
                    "no workflow handoff is set: #{} stays with the hub's usual rules",
                    task.key
                ));
            }
        }
        if let Some(raw) = on_reject_of(task) {
            out["on_reject"] = match Target::of(raw, &tasks) {
                Some(target) => self.reject_preview(task, &target, &tasks).await,
                None => json!({ "name": raw, "note": "empty" }),
            };
        }
        Ok(out)
    }

    /// The `handoff_preview` tool: `task` names the task, and its issuer (or the run's lead)
    /// looks at what would be sent.
    pub(crate) async fn handoff_preview_tool(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let id = self.task_ref(caller, &input).await?;
        let (run, task) = self.task_of(id).await?;
        if task.issuer_or(run.planner) != caller.id && run.planner != caller.id {
            return Err(CoreError::Conflict(format!(
                "only the issuer of #{} or the run's lead previews its handoffs",
                task.key
            )));
        }
        self.handoff_preview(&run, &task).await
    }

    async fn next_preview(&self, run: &Run, task: &Task, target: &Target, tasks: &[Task]) -> Value {
        let when = "when this task is accepted";
        let machine = crate::machine::current_async().await;
        match target {
            Target::Step(key) => match tasks.iter().find(|t| t.key == *key) {
                Some(step) => json!({
                    "goes_to": format!("#{key}"),
                    "who": self.worker_of(step).await,
                    "when": when,
                    "state": step.status,
                    // What the step's own worker is started with.
                    "brief": brief::assignment_with(step, &machine),
                }),
                None => json!({
                    "goes_to": format!("#{key}"),
                    "who": Value::Null,
                    "when": when,
                    "note": format!("the run has no step #{key}, and no teammate of that name"),
                }),
            },
            Target::Teammate(name) => match self.teammate(run, name).await {
                Some(agent) => {
                    let step = self.opened_step(run, task, tasks, &agent);
                    json!({
                        "goes_to": format!("#{}", step.key),
                        "who": agent.name,
                        "when": format!("{when}: the hub opens the step"),
                        "opened": true,
                        "brief": brief::assignment_with(&step, &machine),
                    })
                }
                None => json!({
                    "goes_to": name,
                    "who": Value::Null,
                    "when": when,
                    "note": format!("the run has no step #{name}, and no teammate called {name}"),
                }),
            },
        }
    }

    async fn reject_preview(&self, task: &Task, target: &Target, tasks: &[Task]) -> Value {
        let when = "when it is sent back (task_rework, or a review that fails)";
        match self.reject_route(tasks, target).await {
            Some(agent) => json!({
                "goes_to": target.name(),
                "who": format!("{}, in a new segment of its own", agent.name),
                "when": when,
                // What that session is started with: the notes, then the task's facts.
                "brief": format!(
                    "<the notes it is sent back with>\n\n---\nrework of task #{}\ntask_id: {}\nattempt: {}",
                    task.key,
                    task.id,
                    task.attempts + 1
                ),
            }),
            None => json!({
                "goes_to": target.name(),
                "who": Value::Null,
                "when": when,
                "note": "spec.on_reject names no step and no teammate of the run, so it would go back to its own worker",
            }),
        }
    }

    /// The step `spec.next` opens for a teammate: this task's contract, with the routing
    /// cleared (the next step has no onward routing of its own) and this one named as the
    /// step before it. Built, not stored, so a preview can show it.
    pub(super) fn opened_step(&self, run: &Run, task: &Task, tasks: &[Task], agent: &Agent) -> Task {
        let mut spec = task.spec.clone();
        spec.next = None;
        spec.on_reject = None;
        spec.references
            .push(format!("#{} (the step before this one, merged)", task.key));
        let now = Utc::now();
        Task {
            id: TaskId::new(),
            run_id: run.id,
            key: free_key(tasks, &format!("{}-next", task.key)),
            title: format!("{} (next)", task.title),
            spec,
            depends_on: vec![task.key.clone()],
            issuer: Some(task.issuer_or(run.planner)),
            assignee: None,
            reviewer: None,
            worker_template: Some(agent.id),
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
            // A step of the workflow, not a part split off this task: it starts from the run
            // branch, which holds this task's merge, and does not merge back into it.
            parent: None,
            progress: Some(format!("the step after #{}, which is merged", task.key)),
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    /// Who the work of `spec.on_reject` goes back to: the teammate it names, or the teammate
    /// the step it names is worked by.
    pub(super) async fn reject_route(&self, tasks: &[Task], target: &Target) -> Option<Agent> {
        let id = match target {
            Target::Teammate(name) => self.agent_by_ref(name).await.ok()?.id,
            // A step goes back to the teammate it is for.
            Target::Step(key) => tasks.iter().find(|t| t.key == *key)?.worker_template?,
        };
        self.store.get_agent(id).await.ok()
    }

    /// Who works a step, as a person reads it.
    pub(super) async fn worker_of(&self, step: &Task) -> String {
        match step.worker_template {
            Some(template) => self
                .name_of(template)
                .await
                .unwrap_or_else(|| "a teammate".into()),
            None => "the run's default worker".into(),
        }
    }

    /// The teammate `name` of the run, if it has one: its worker, reviewer, or a member of its team.
    pub(super) async fn teammate(&self, run: &Run, name: &str) -> Option<Agent> {
        let agent = self.agent_by_ref(name).await.ok()?;
        let in_run = run.config.worker == agent.id
            || run.config.reviewer == Some(agent.id)
            || run.config.team.contains(&agent.id);
        in_run.then_some(agent)
    }

    /// Context tokens `agent` last reported in use (`agent.usage`), if it ever did.
    pub(crate) fn context_of(&self, agent: AgentId) -> Option<u64> {
        crate::engine::lock_unpoisoned(&self.contexts)
            .get(&agent)
            .copied()
    }

    pub(crate) fn record_context(&self, agent: AgentId, used: u64) {
        if used > 0 {
            crate::engine::lock_unpoisoned(&self.contexts).insert(agent, used);
        }
    }
}
