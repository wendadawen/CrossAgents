//! Lead placement and team/task-assignment resolution.

use std::path::Path;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentKey, AgentStatus, ClaimRole, CoreError, PlannedTask, Role, Run,
    RunConfig, RunId, SegmentPlan, SegmentSession,
};

use super::{COPIED_LEAD_NOTE, Orchestrator};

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
            let lead = self.store.get_agent(&AgentKey::Id(planner.id)).await?;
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
        let lead = self.store.get_agent(&AgentKey::Id(planner.id)).await?;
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
        self.may_take_self_with_move(run, planner, restore, !run.in_place && !same_checkout)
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
        if !run.in_place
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
        Ok((
            self.store.get_agent(&AgentKey::Id(planner.id)).await?,
            false,
        ))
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
                role: Role::Planner,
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
    pub(crate) async fn gather_team(&self, config: &RunConfig) -> Result<Vec<Agent>, CoreError> {
        let mut team: Vec<Agent> = Vec::new();
        let mut add = |agent: Agent| {
            if !team.iter().any(|a| a.id == agent.id) {
                team.push(agent);
            }
        };
        let worker = self.store.get_agent(&AgentKey::Id(config.worker)).await?;
        if worker.role != Role::Planner {
            add(worker);
        }
        if !config.team.is_empty() {
            for id in config.team.iter().copied().chain(config.reviewer) {
                add(self.store.get_agent(&AgentKey::Id(id)).await?);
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
            if let Ok(agent) = self.store.get_agent(&AgentKey::Id(id)).await {
                team.push(agent);
            }
        }
        Ok(team)
    }

    /// Resolves each planned task's `assignee` and `reviewer` to sessions: for a new execution
    /// session (`fresh`, the default) a teammate or any other session to copy, or, with
    /// `fresh: false`, any session of the run's workspace that may work on it itself. A session's role is how it was made, not what it may do: a
    /// chat session (a `planner`) can review or take a task like anyone.
    pub(crate) async fn resolve_assignments(
        &self,
        run: &Run,
        tasks: &[PlannedTask],
    ) -> Result<Vec<(Option<AgentId>, Option<AgentId>)>, CoreError> {
        let mut team = self.team_of(run).await?;
        // The run's own reviewer reviews though it does no tasks of its own.
        if let Some(reviewer) = run.config.reviewer
            && !team.iter().any(|a| a.id == reviewer)
            && let Ok(agent) = self.store.get_agent(&AgentKey::Id(reviewer)).await
        {
            team.push(agent);
        }
        let mut problems = Vec::new();
        let mut resolved = Vec::new();
        for t in tasks {
            let worker = self
                .pick(
                    run,
                    &team,
                    &t.key,
                    t.assignee.as_deref(),
                    Role::Worker,
                    t.fresh,
                    t.restore,
                    &mut problems,
                )
                .await;
            let reviewer = self
                .pick(
                    run,
                    &team,
                    &t.key,
                    t.reviewer.as_deref(),
                    Role::Reviewer,
                    t.reviewer_fresh,
                    false,
                    &mut problems,
                )
                .await;
            if let Ok(agent) = self
                .store
                .get_agent(&AgentKey::Id(worker.unwrap_or(run.config.worker)))
                .await
                && let Some(reason) = crate::approval::unusable_for(
                    self.store.as_ref(),
                    &agent,
                    Some(&run.config.policy),
                )
                .await?
            {
                problems.push(format!("task {:?}: {}: {reason}", t.key, agent.name));
            }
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

    /// One assignment of [`Self::resolve_assignments`]; what is wrong goes in `problems`.
    #[allow(clippy::too_many_arguments)]
    async fn pick(
        &self,
        run: &Run,
        team: &[Agent],
        task: &str,
        name: Option<&str>,
        role: Role,
        fresh: bool,
        restore: bool,
        problems: &mut Vec<String>,
    ) -> Option<AgentId> {
        let field = if role == Role::Worker {
            "assignee"
        } else {
            "reviewer"
        };
        let Some(name) = name else {
            if !fresh {
                problems.push(format!(
                    "task {task:?}: fresh: false needs {field}: the session that works on it itself"
                ));
            }
            return None;
        };
        // Only teammates of this work group do its tasks (and the lead itself): nobody is
        // copied for a task, so a name that is not on the team has no one behind it.
        let mate = match team.iter().find(|a| a.name == name) {
            Some(agent) => Some(agent.clone()),
            None => match self.store.get_agent(&AgentKey::Name(name.to_owned())).await {
                Ok(agent) if agent.id == run.planner => Some(agent),
                _ => None,
            },
        };
        let Some(agent) = mate else {
            let known: Vec<&str> = team.iter().map(|a| a.name.as_str()).collect();
            problems.push(format!(
                "task {task:?}: no teammate named {name:?} for {field} (team: {}; only the work group's teammates take tasks)",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ));
            return None;
        };
        if fresh {
            // A new session of the teammate itself: nothing more to check until it starts.
            return Some(agent.id);
        }
        // The conversation it has now goes into the task: that needs its driver to move it.
        match self.may_take_self(run, &agent, restore).await {
            Ok(()) => Some(agent.id),
            Err(err) => {
                problems.push(format!("task {task:?}: {err}"));
                None
            }
        }
    }
}
