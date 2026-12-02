//! Plan submission, approval, settlement, and rejection.

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentKey, CoreError, EventKind, MessageSource, NoticeClass, PlannedTask, Run,
    RunId, RunPolicy, RunStatus, Task, TaskId, TaskReport, TaskStatus,
};

use crate::plan::{self, PlannedTaskInput};

use super::{Approval, Orchestrator, TaskOverride};

impl Orchestrator {
    /// The newest run in `Planning` led by `planner`.
    async fn planning_run_of(&self, planner: AgentId) -> Result<Run, CoreError> {
        let led: Vec<Run> = self
            .store
            .list_runs()
            .await?
            .into_iter()
            .filter(|r| r.planner == planner && !r.status.is_terminal())
            .collect();
        if let Some(run) = led.iter().find(|r| r.status == RunStatus::Planning) {
            return Ok(run.clone());
        }
        if led.is_empty() {
            // A planner the person talks to in a chat.
            return Err(CoreError::Conflict(
                "you lead no run: this is a conversation with the person. Do the work here yourself or bring in teammates (agent_spawn, agent_send), or propose a Work on a branch of its own with work_start"
                    .into(),
            ));
        }
        Err(CoreError::Conflict(
            "you have no run waiting for a plan".into(),
        ))
    }

    pub(crate) async fn submit_plan(
        &self,
        caller: &Agent,
        inputs: Vec<PlannedTaskInput>,
    ) -> Result<Run, CoreError> {
        let run = self.planning_run_of(caller.id).await?;
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        if run.status != RunStatus::Planning {
            return Err(CoreError::Conflict(
                "the run is no longer waiting for a plan".into(),
            ));
        }
        let draft: Vec<PlannedTask> = inputs
            .iter()
            .cloned()
            .map(|t| t.into_planned(None, None))
            .collect();
        plan::validate(&draft)
            .map_err(|problems| CoreError::Conflict(format!("the plan is invalid:\n{problems}")))?;
        // A handoff that names nothing, or a step the stage gate could never release, is
        // refused here, before anything of it takes effect.
        self.check_routes(&draft)
            .await
            .map_err(|problems| CoreError::Conflict(format!("the plan is invalid:\n{problems}")))?;
        let tasks = self.resolve_plan_inputs(&run, inputs).await?;
        let keys = tasks.iter().map(|t| t.key.clone()).collect();
        run.plan = tasks;
        run.note = None;
        self.set_run_status(&mut run, RunStatus::AwaitingApproval, None)
            .await?;
        self.publish(EventKind::RunPlanSubmitted {
            id: run.id,
            tasks: keys,
        })
        .await;
        if run.config.auto_approves() {
            self.approve_locked(&mut run, &[], &[]).await?;
        }
        Ok(run)
    }

    pub async fn approve(&self, id: RunId, approval: Approval) -> Result<Run, CoreError> {
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if run.status != RunStatus::AwaitingApproval {
            return Err(CoreError::Conflict(format!(
                "run is {:?}, not awaiting approval",
                run.status
            )));
        }
        let (changes, overrides) = self.settle(&mut run, approval).await?;
        self.approve_locked(&mut run, &changes, &overrides).await?;
        Ok(run)
    }

    /// Applies the person's choices to the run before its tasks are created; returns what
    /// differs from the plan and the run's settings, for the lead, and the model and effort
    /// picked for single tasks. A worker picked for a task is one of the run's team (or the
    /// lead itself): nobody is added to the team or created for the pick.
    async fn settle(
        &self,
        run: &mut Run,
        approval: Approval,
    ) -> Result<(Vec<String>, Vec<(String, TaskOverride)>), CoreError> {
        let mut changes = Vec::new();
        if let Some(policy) = approval.policy {
            changes.extend(policy_changes(&run.config.policy, &policy));
            run.config.policy = policy;
        }
        for (key, worker) in approval.assignees {
            let Some(index) = run.plan.iter().position(|t| t.key == key) else {
                return Err(CoreError::Conflict(format!("the plan has no task {key:?}")));
            };
            let next_name = match worker {
                None => None,
                Some(id) => {
                    let agent = self.store.get_agent(&AgentKey::Id(id)).await?;
                    self.require_teammate(run, &agent).await?;
                    Some(agent.name)
                }
            };
            if run.plan[index].assignee != worker {
                let prev_name = match run.plan[index].assignee {
                    Some(id) => self
                        .store
                        .get_agent(&AgentKey::Id(id))
                        .await
                        .map(|a| a.name)
                        .unwrap_or_else(|_| id.to_string()),
                    None => "the default worker".into(),
                };
                changes.push(format!(
                    "#{key} goes to {} (your plan said {prev_name})",
                    next_name.as_deref().unwrap_or("the default worker"),
                ));
            }
            run.plan[index].assignee = worker;
        }
        let mut overrides = Vec::new();
        for (key, pick) in approval.overrides {
            if !run.plan.iter().any(|t| t.key == key) {
                return Err(CoreError::Conflict(format!("the plan has no task {key:?}")));
            }
            let clean = |v: Option<String>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
            let pick = TaskOverride {
                model: clean(pick.model),
                effort: clean(pick.effort).map(|e| e.to_lowercase()),
            };
            if pick == TaskOverride::default() {
                continue;
            }
            let mut parts = Vec::new();
            if let Some(model) = &pick.model {
                parts.push(format!("model {model}"));
            }
            if let Some(effort) = &pick.effort {
                parts.push(format!("reasoning effort {effort}"));
            }
            changes.push(format!(
                "#{key} runs on {} for this task only",
                parts.join(" and ")
            ));
            overrides.push((key, pick));
        }
        Ok((changes, overrides))
    }

    /// Creates the plan's tasks and starts them. The lead hears who does each task, and
    /// `changes`: what the person changed when approving.
    async fn approve_locked(
        &self,
        run: &mut Run,
        changes: &[String],
        overrides: &[(String, TaskOverride)],
    ) -> Result<(), CoreError> {
        if run.status != RunStatus::AwaitingApproval {
            return Err(CoreError::Conflict(format!(
                "run is {:?}, not awaiting approval",
                run.status
            )));
        }
        let now = Utc::now();
        let assignments = self.resolve_assignments(run, &run.plan).await?;
        let mut who = Vec::new();
        for (planned, (worker_template, _)) in run.plan.iter().zip(&assignments) {
            let template = worker_template.unwrap_or(run.config.worker);
            let name = match self.store.get_agent(&AgentKey::Id(template)).await {
                Ok(agent) => format!(
                    "{} ({})",
                    agent.name,
                    agent.model.as_deref().unwrap_or(&agent.plugin)
                ),
                Err(_) => "the default worker".into(),
            };
            // The teammate itself does it: in a new session of its own, or (`fresh: false`)
            // in the conversation it has.
            if planned.fresh {
                who.push(format!("#{} 交给 {name}（新会话）", planned.key));
            } else {
                who.push(format!(
                    "#{} 交给 {name}（接着它当前的对话）",
                    planned.key
                ));
            }
        }
        for (planned, (worker_template, reviewer_template)) in run.plan.iter().zip(assignments) {
            let pick = overrides.iter().find(|(key, _)| *key == planned.key);
            let task = Task {
                id: TaskId::new(),
                run_id: run.id,
                key: planned.key.clone(),
                title: planned.title.clone(),
                spec: planned.spec.clone(),
                depends_on: planned.depends_on.clone(),
                assignee: None,
                reviewer: None,
                worker_template,
                reviewer_template,
                worker_fresh: planned.fresh,
                worker_restore: planned.restore,
                worker_session: None,
                reviewer_session: None,
                model: pick.and_then(|(_, p)| p.model.clone()),
                effort: pick.and_then(|(_, p)| p.effort.clone()),
                reviewer_fresh: planned.reviewer_fresh,
                status: TaskStatus::Pending,
                attempts: 0,
                runs: Vec::new(),
                nudges: 0,
                branch: None,
                worktree: None,
                report: TaskReport::default(),
                issuer: Some(run.planner),
                progress: None,
                handoffs: Vec::new(),
                parent: None,
                created_at: now,
                updated_at: now,
            };
            self.store.insert_task(&task).await?;
        }
        // `spec.next` says which step follows which: the step it names waits
        // for the task that names it, so the plan writes the workflow once.
        self.link_next(run).await?;
        self.set_run_status(run, RunStatus::Running, None).await?;
        let mut text = format!(
            "The plan of run {} was approved: {} task(s) start as their dependencies allow.
Who does each task: {}
Each task is done by its teammate itself, in a segment of its own on it; to reach whoever has a task, message that teammate by name (agent_send).",
            run.id,
            run.plan.len(),
            who.join(", ")
        );
        if !changes.is_empty() {
            text.push_str(&format!(
                "
The person changed: {}",
                changes.join("; ")
            ));
        }
        self.notice(
            run.planner,
            &format!("run:{}", run.id),
            &text,
            NoticeClass::Decide,
        )
        .await;
        self.schedule(run).await
    }

    pub async fn reject(&self, id: RunId, reason: String) -> Result<Run, CoreError> {
        let _guard = self.lock(id).await;
        let mut run = self.store.get_run(id).await?;
        if run.status != RunStatus::AwaitingApproval {
            return Err(CoreError::Conflict(format!(
                "run is {:?}, not awaiting approval",
                run.status
            )));
        }
        run.plan.clear();
        self.set_run_status(&mut run, RunStatus::Planning, Some(reason.clone()))
            .await?;
        // The person's words, as they wrote them.
        self.deliver(
            run.planner,
            MessageSource::Human,
            format!(
                "The plan of run {} was not approved:
{}",
                run.id,
                reason.trim()
            ),
        );
        Ok(run)
    }
}

/// What a person's new policy changes, in words the lead acts on.
fn policy_changes(old: &RunPolicy, new: &RunPolicy) -> Vec<String> {
    use crossagents_core::{AskPolicy, LandPolicy};
    let mut out = Vec::new();
    if old.land != new.land {
        out.push(
            match new.land {
                LandPolicy::Manual => "the person lands the result; do not land it yourself",
                LandPolicy::Auto => "you may land the result yourself (run_land)",
                LandPolicy::Pr => "you may open a pull request for the result (run_land)",
            }
            .to_owned(),
        );
    }
    if old.human_ask != new.human_ask {
        out.push(match new.human_ask {
            AskPolicy::Allow => "questions to the person wait for the answer".to_owned(),
            AskPolicy::Timeout => format!(
                "questions to the person fall back to their default after {} minutes",
                new.ask_timeout_minutes
            ),
            AskPolicy::Deny => "do not ask the person; decide yourself".to_owned(),
        });
    }
    out
}
