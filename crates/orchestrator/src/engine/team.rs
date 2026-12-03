//! Lead placement and team/task-assignment resolution.

use std::path::Path;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, ClaimRole, CoreError, PlannedTask, Run, RunConfig, RunId,
    SegmentPlan, SegmentSession,
};

use crate::plan::PlannedTaskInput;

use super::{COPIED_LEAD_NOTE, Orchestrator};

struct PickSpec<'a> {
    task: &'a str,
    field: &'a str,
    fresh: bool,
    restore: bool,
}

impl Orchestrator {
    /// The run's lead, working in `dir`: `planner` itself, held for the run. Moved in with
    /// its conversation when its driver resumes a session in another directory (or it never
    /// started one); else in a new CLI session of its own (a segment), and `send_home` brings
    /// it back to its conversation. Busy when `planner` works for another run, is in a turn
    /// or is answering a person.
    pub(crate) async fn lead_in(
        &self,
        planner: &Agent,
        run: RunId,
        dir: &Path,
    ) -> Result<(Agent, bool), CoreError> {
        let never_started = planner.status == AgentStatus::Stopped
            && self.store.last_session_id(planner.id).await?.is_none();
        if never_started || self.host.can_move(planner).await {
            self.claim(planner, run, None, ClaimRole::Lead, false)
                .await?;
            if let Err(err) = self.host.place(planner.id, dir, true).await {
                let _ = self.store.release_agent(planner.id, run).await;
                return Err(err);
            }
            let lead = self.store.get_agent(planner.id).await?;
            return Ok((lead, false));
        }
        // Its driver cannot resume a session in another directory: like a teammate on a task,
        // the lead itself opens a new CLI session in the run's checkout (a segment of its
        // life) and goes home, to its own conversation, when the run lets go of it. Busy only
        // while a person waits on it or something holds it.
        if self.host.serving_person(planner.id).await {
            return Err(CoreError::Busy(format!(
                "{} is answering a person, or a person's message waits for it: try again later",
                planner.name
            )));
        }
        self.claim(planner, run, None, ClaimRole::Lead, false)
            .await?;
        let plan = SegmentPlan::new(SegmentSession::New);
        if let Err(err) = self.host.begin_segment(planner.id, dir, &plan).await {
            let _ = self.store.release_agent(planner.id, run).await;
            let _ = self.host.send_home(planner.id).await;
            return Err(err);
        }
        let lead = self.store.get_agent(planner.id).await?;
        Ok((lead, false))
    }

    pub(crate) async fn lead_self(
        &self,
        run: &Run,
        planner: &Agent,
        restore: bool,
        allow_serving_person: bool,
    ) -> Result<(Agent, bool), CoreError> {
        let same_checkout = planner.cwd == self.integration_path(run);
        let continuing = same_checkout
            && run.work_id.is_some()
            && self.store.list_runs().await?.iter().any(|old| {
                old.work_id == run.work_id && old.planner == planner.id && old.status.is_terminal()
            });
        self.may_take_self_with_move(
            run,
            planner,
            restore,
            run.works_in_checkout() && !same_checkout,
        )
        .await?;
        if !allow_serving_person && self.host.serving_person(planner.id).await {
            return Err(CoreError::Busy(format!(
                "{} is answering a person, or a person's message waits for it: try again later",
                planner.name
            )));
        }
        let copied_lead = continuing
            && run
                .lead_note
                .as_deref()
                .is_some_and(|n| n.contains(COPIED_LEAD_NOTE));
        self.claim(planner, run.id, None, ClaimRole::Lead, copied_lead)
            .await?;
        if planner.archived_at.is_some()
            && let Err(err) = self.host.restore_agent(planner.id).await
        {
            let _ = self.store.release_agent(planner.id, run.id).await;
            return Err(err);
        }
        if run.works_in_checkout()
            && !same_checkout
            && let Err(err) = self
                .host
                .place(planner.id, &self.integration_path(run), true)
                .await
        {
            let _ = self.store.release_agent(planner.id, run.id).await;
            let _ = self.host.send_home(planner.id).await;
            return Err(err);
        }
        Ok((self.store.get_agent(planner.id).await?, false))
    }

    /// A lead of its own for a run proposed from a conversation: an independent session with
    /// `planner`'s model and settings, archived when the run lets go. Starts without that
    /// conversation: `true` then.
    pub(crate) async fn fresh_lead(
        &self,
        planner: &Agent,
        run: RunId,
        dir: &Path,
    ) -> Result<(Agent, bool), CoreError> {
        let mut config = planner.config.clone();
        // Its own execution identity, not a standalone conversation.
        if !config.is_object() {
            config = serde_json::json!({});
        }
        config["spawned_by_run"] = serde_json::json!(run);
        let now = Utc::now();
        let copy = self
            .host
            .spawn_agent(Agent {
                id: AgentId::new(),
                // A made-up person's name.
                name: String::new(),
                name_source: crossagents_core::NameSource::Generated,
                cwd: dir.to_path_buf(),
                config,
                status: AgentStatus::Stopped,
                created_at: now,
                updated_at: now,
                topic: None,
                archived_at: None,
                home: planner.home().to_path_buf(),
                ..planner.clone()
            })
            .await?;
        // Made for this run: an execution session of it, archived when the run lets go.
        self.claim(&copy, run, None, ClaimRole::Lead, true).await?;
        Ok((copy, true))
    }

    /// The run's team: exactly the given teammates, plus the run's worker and reviewer. With
    /// none given, just the default worker (nobody when that is the lead: its copies are no
    /// teammates, the team is then empty and counts as one implicit member). The team follows
    /// the work group: later rounds copy it, and `PUT /v1/works/{id}/team` changes it.
    pub(crate) async fn gather_team(
        &self,
        planner: AgentId,
        config: &RunConfig,
    ) -> Result<Vec<Agent>, CoreError> {
        let mut team: Vec<Agent> = Vec::new();
        let mut add = |agent: Agent| {
            if !team.iter().any(|a| a.id == agent.id) {
                team.push(agent);
            }
        };
        let worker = self.store.get_agent(config.worker).await?;
        if worker.id != planner {
            add(worker);
        }
        if !config.team.is_empty() {
            for id in config.team.iter().copied().chain(config.reviewer) {
                add(self.store.get_agent(id).await?);
            }
        }
        Ok(team)
    }

    /// The run's teammates; a run with no team listed has just its worker and reviewer.
    pub(crate) async fn team_of(&self, run: &Run) -> Result<Vec<Agent>, CoreError> {
        let ids: Vec<AgentId> = if run.config.team.is_empty() {
            [Some(run.config.worker), run.config.reviewer]
                .into_iter()
                .flatten()
                .collect()
        } else {
            run.config.team.clone()
        };
        let mut team = Vec::new();
        for id in ids {
            // A teammate removed since the run started is simply no longer assignable.
            if let Ok(agent) = self.store.get_agent(id).await {
                team.push(agent);
            }
        }
        Ok(team)
    }

    async fn assignable_team(&self, run: &Run) -> Result<Vec<Agent>, CoreError> {
        let mut team = self.team_of(run).await?;
        // The run's own reviewer reviews though it does no tasks of its own.
        if let Some(reviewer) = run.config.reviewer
            && !team.iter().any(|a| a.id == reviewer)
            && let Ok(agent) = self.store.get_agent(reviewer).await
        {
            team.push(agent);
        }
        Ok(team)
    }

    /// Teammates a plan may name, plus the lead (a task may be given back to them).
    pub(crate) async fn assignment_scope(&self, run: &Run) -> Result<Vec<Agent>, CoreError> {
        let mut team = self.assignable_team(run).await?;
        if !team.iter().any(|agent| agent.id == run.planner)
            && let Ok(lead) = self.store.get_agent(run.planner).await
        {
            team.push(lead);
        }
        Ok(team)
    }

    /// Who a workflow route (`next` / `on_reject`) may name: the run's worker, reviewer
    /// and team. The lead is included only when they are already one of those.
    pub(crate) async fn handoff_scope(&self, run: &Run) -> Result<Vec<Agent>, CoreError> {
        let mut ids = vec![run.config.worker];
        if let Some(id) = run.config.reviewer {
            ids.push(id);
        }
        ids.extend(run.config.team.iter().copied());
        let mut agents: Vec<Agent> = Vec::new();
        for id in ids {
            if agents.iter().any(|agent| agent.id == id) {
                continue;
            }
            if let Ok(agent) = self.store.get_agent(id).await {
                agents.push(agent);
            }
        }
        Ok(agents)
    }

    /// Resolves LLM-supplied `PlannedTaskInput` rows (whose `assignee` / `reviewer` may be
    /// teammate names or ids) into stored `PlannedTask` values carrying strict `AgentId`s.
    pub(crate) async fn resolve_plan_inputs(
        &self,
        run: &Run,
        inputs: Vec<PlannedTaskInput>,
    ) -> Result<Vec<PlannedTask>, CoreError> {
        let team = self.assignment_scope(run).await?;
        let mut problems = Vec::new();
        let mut resolved = Vec::with_capacity(inputs.len());
        for input in inputs {
            let worker = self
                .pick_by_ref(
                    run,
                    &team,
                    input.assignee.as_deref(),
                    PickSpec {
                        task: &input.key,
                        field: "assignee",
                        fresh: input.fresh,
                        restore: input.restore,
                    },
                    &mut problems,
                )
                .await?;
            let reviewer = self
                .pick_by_ref(
                    run,
                    &team,
                    input.reviewer.as_deref(),
                    PickSpec {
                        task: &input.key,
                        field: "reviewer",
                        fresh: input.reviewer_fresh,
                        restore: false,
                    },
                    &mut problems,
                )
                .await?;
            self.check_worker_usable(run, &input.key, worker, &mut problems)
                .await?;
            resolved.push(input.into_planned(worker, reviewer));
        }
        if problems.is_empty() {
            Ok(resolved)
        } else {
            Err(CoreError::Conflict(format!(
                "the plan is invalid:\n{}",
                problems.join("\n")
            )))
        }
    }

    /// Validates each stored planned task's `assignee` and `reviewer` `AgentId`s against the
    /// run's team and session-movement constraints before creating tasks.
    pub(crate) async fn resolve_assignments(
        &self,
        run: &Run,
        tasks: &[PlannedTask],
    ) -> Result<Vec<(Option<AgentId>, Option<AgentId>)>, CoreError> {
        let team = self.assignable_team(run).await?;
        let mut problems = Vec::new();
        let mut resolved = Vec::new();
        for t in tasks {
            let worker = self
                .pick_by_id(
                    run,
                    &team,
                    t.assignee,
                    PickSpec {
                        task: &t.key,
                        field: "assignee",
                        fresh: t.fresh,
                        restore: t.restore,
                    },
                    &mut problems,
                )
                .await;
            let reviewer = self
                .pick_by_id(
                    run,
                    &team,
                    t.reviewer,
                    PickSpec {
                        task: &t.key,
                        field: "reviewer",
                        fresh: t.reviewer_fresh,
                        restore: false,
                    },
                    &mut problems,
                )
                .await;
            self.check_worker_usable(run, &t.key, worker, &mut problems)
                .await?;
            resolved.push((worker, reviewer));
        }
        if problems.is_empty() {
            Ok(resolved)
        } else {
            Err(CoreError::Conflict(format!(
                "the plan is invalid:\n{}",
                problems.join("\n")
            )))
        }
    }

    async fn check_worker_usable(
        &self,
        run: &Run,
        task: &str,
        worker: Option<AgentId>,
        problems: &mut Vec<String>,
    ) -> Result<(), CoreError> {
        if let Ok(agent) = self
            .store
            .get_agent(worker.unwrap_or(run.config.worker))
            .await
            && let Some(reason) =
                crate::approval::unusable_for(self.store.as_ref(), &agent, Some(&run.config.policy))
                    .await?
        {
            problems.push(format!("task {task:?}: {}: {reason}", agent.name));
        }
        Ok(())
    }

    /// Boundary lookup for an LLM-provided teammate name or agent id.
    /// `team` is the only set of agents the field may name.
    async fn pick_by_ref(
        &self,
        run: &Run,
        team: &[Agent],
        raw: Option<&str>,
        spec: PickSpec<'_>,
        problems: &mut Vec<String>,
    ) -> Result<Option<AgentId>, CoreError> {
        let PickSpec {
            task,
            field,
            fresh,
            restore,
        } = spec;
        let Some(raw) = raw.map(str::trim).filter(|name| !name.is_empty()) else {
            if !fresh {
                problems.push(format!(
                    "task {task:?}: fresh: false needs {field}: the session that works on it itself"
                ));
            }
            return Ok(None);
        };
        let picked = match self.resolve_address(raw, team).await? {
            crate::tools::address::Resolved::One(agent) => Some(agent),
            crate::tools::address::Resolved::Ambiguous(count) => {
                problems.push(format!(
                    "task {task:?}: {raw:?} names {count} teammates for {field}; pass an agent id"
                ));
                None
            }
            crate::tools::address::Resolved::OutOfScope(_) => {
                let known: Vec<&str> = team.iter().map(|a| a.name.as_str()).collect();
                problems.push(format!(
                    "task {task:?}: no teammate named {raw:?} for {field} (team: {}; only the work group's teammates take tasks)",
                    if known.is_empty() {
                        "none".to_owned()
                    } else {
                        known.join(", ")
                    }
                ));
                None
            }
        };
        let Some(agent) = picked else {
            return Ok(None);
        };
        Ok(self
            .validate_picked_agent(run, &agent, task, fresh, restore, problems)
            .await)
    }

    /// Strict validation for an already-resolved `AgentId`.
    async fn pick_by_id(
        &self,
        run: &Run,
        team: &[Agent],
        id: Option<AgentId>,
        spec: PickSpec<'_>,
        problems: &mut Vec<String>,
    ) -> Option<AgentId> {
        let PickSpec {
            task,
            field,
            fresh,
            restore,
        } = spec;
        let Some(id) = id else {
            if !fresh {
                problems.push(format!(
                    "task {task:?}: fresh: false needs {field}: the session that works on it itself"
                ));
            }
            return None;
        };
        let mate = match team.iter().find(|a| a.id == id) {
            Some(agent) => Some(agent.clone()),
            None if id == run.planner => self.store.get_agent(id).await.ok(),
            None => None,
        };
        let Some(agent) = mate else {
            let known: Vec<&str> = team.iter().map(|a| a.name.as_str()).collect();
            problems.push(format!(
                "task {task:?}: teammate {id} is not on the team for {field} (team: {}; only the work group's teammates take tasks)",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ));
            return None;
        };
        self.validate_picked_agent(run, &agent, task, fresh, restore, problems)
            .await
    }

    async fn validate_picked_agent(
        &self,
        run: &Run,
        agent: &Agent,
        task: &str,
        fresh: bool,
        restore: bool,
        problems: &mut Vec<String>,
    ) -> Option<AgentId> {
        if fresh {
            // A new session of the teammate itself: nothing more to check until it starts.
            return Some(agent.id);
        }
        // The conversation it has now goes into the task: that needs its driver to move it.
        match self.may_take_self(run, agent, restore).await {
            Ok(()) => Some(agent.id),
            Err(err) => {
                problems.push(format!("task {task:?}: {err}"));
                None
            }
        }
    }
}
