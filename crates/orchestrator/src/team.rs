//! The lead's say over the team: recruit teammates for a run,
//! retire them, change a teammate's model, interrupt a turn. Bounded by the run's policy.

use chrono::Utc;
use crossagents_core::{Agent, AgentId, AgentStatus, CoreError, Run, RunPolicy};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;
use crate::tools::args;

/// `config` key marking an agent recruited by a run.
const SPAWNED_BY: &str = "spawned_by_run";

/// `config` key naming the work group (by id) an agent was recruited for; teammates picked
/// from existing conversations do not carry it.
pub(crate) const RECRUITED_FOR: &str = "recruited_for";

fn spawned_by(agent: &Agent) -> Option<String> {
    agent
        .config
        .get(SPAWNED_BY)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// What `agent_spawn` takes, in a run or in a conversation.
#[derive(Deserialize)]
struct SpawnArgs {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    plugin: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

/// A conversation's recruiting policy: its `config.policy`, else up to 3 recruits, any model
/// a logged-in account can run, no spend cap.
pub(crate) fn chat_policy(agent: &Agent) -> RunPolicy {
    agent
        .config
        .get("policy")
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or(RunPolicy {
            max_agents: 3,
            ..RunPolicy::default()
        })
}

impl Orchestrator {
    /// The open run the caller leads.
    async fn lead_run(&self, caller: &Agent) -> Result<Run, CoreError> {
        match self.run_of(caller.id).await? {
            Some((run, _)) if run.planner == caller.id && !run.status.is_terminal() => Ok(run),
            _ => Err(CoreError::Conflict("you lead no open run".into())),
        }
    }

    /// Agents the lead may manage: on the run's team, working on one of its tasks, or
    /// recruited by it.
    async fn run_member_agents(&self, run: &Run) -> Result<Vec<Agent>, CoreError> {
        let tasks = self.store.list_tasks(run.id).await?;
        let run_id = run.id.to_string();
        let mut agents = Vec::new();
        for agent in self.store.list_agents().await? {
            let member = run.config.team.contains(&agent.id)
                || run.config.worker == agent.id
                || spawned_by(&agent).as_deref() == Some(run_id.as_str())
                || tasks
                    .iter()
                    .any(|task| task.assignee == Some(agent.id) || task.reviewer == Some(agent.id));
            if member {
                agents.push(agent);
            }
        }
        Ok(agents)
    }

    /// An agent the lead may manage, named or identified from [`Self::run_member_agents`].
    async fn run_member(&self, run: &Run, name: &str) -> Result<Agent, CoreError> {
        let scope = self.run_member_agents(run).await?;
        match self.resolve_address(name, &scope).await? {
            crate::tools::address::Resolved::One(agent) => Ok(agent),
            crate::tools::address::Resolved::OutOfScope(Some(agent)) => Err(CoreError::Conflict(
                format!("{} is not part of your run", agent.name),
            )),
            crate::tools::address::Resolved::OutOfScope(None) => Err(CoreError::NotFound {
                kind: "agent",
                id: name.trim().to_owned(),
            }),
            crate::tools::address::Resolved::Ambiguous(count) => Err(CoreError::Conflict(format!(
                "{:?} names {count} agents in your run; pass an agent id",
                name.trim()
            ))),
        }
    }

    /// Teammates `caller` may retire: its work group's team, and the run it leads.
    async fn retire_scope(&self, caller: &Agent) -> Result<Vec<Agent>, CoreError> {
        let mut scope: Vec<Agent> = Vec::new();
        if let Some(work) = self.work_led_by(caller.id).await? {
            for id in work.team {
                if let Ok(agent) = self.store.get_agent(id).await
                    && scope.iter().all(|known| known.id != agent.id)
                {
                    scope.push(agent);
                }
            }
        }
        if let Some((run, _)) = self.run_of(caller.id).await?
            && run.planner == caller.id
            && !run.status.is_terminal()
        {
            for agent in self.run_member_agents(&run).await? {
                if scope.iter().all(|known| known.id != agent.id) {
                    scope.push(agent);
                }
            }
        }
        Ok(scope)
    }

    /// `agent_spawn`: a run's lead recruits for the run; a conversation outside any run
    /// recruits for itself (chat mode). Both within their policy; a refusal says why.
    pub(crate) async fn agent_spawn(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let a: SpawnArgs = args(input)?;
        match self.run_of(caller.id).await? {
            Some((run, _)) if !run.status.is_terminal() => {
                if run.planner != caller.id {
                    return Err(CoreError::Conflict(format!(
                        "not recruited: you work in the run \"{}\", and only its lead recruits; ask the lead with agent_send if the team needs someone",
                        run.title
                    )));
                }
                self.run_spawn(run, a).await
            }
            _ => self.chat_spawn(caller, a).await,
        }
    }

    /// Puts `agent` on the run's team if it is not there. An empty team stood for the default
    /// worker alone, so that worker is written down first.
    pub(crate) async fn join_team(
        &self,
        run_id: crossagents_core::RunId,
        agent: &Agent,
    ) -> Result<(), CoreError> {
        let work_id = self.store.get_run(run_id).await?.work_id;
        let _work_guard = if let Some(id) = work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        {
            let _guard = self.lock(run_id).await;
            let mut run = self.store.get_run(run_id).await?;
            if !run.config.team.contains(&agent.id) {
                if run.config.team.is_empty() && run.config.worker != run.planner {
                    run.config.team.push(run.config.worker);
                }
                run.config.team.push(agent.id);
                run.updated_at = Utc::now();
                self.store.update_run(&run).await?;
            }
        }
        // The group's team follows, so the next round starts with the same people.
        if let Some(id) = work_id {
            let mut work = self.store.get_work(id).await?;
            if !work.team.contains(&agent.id) {
                work.team.push(agent.id);
                work.updated_at = Utc::now();
                self.store.update_work(&work).await?;
            }
        }
        Ok(())
    }

    fn check_recruit_name(&self, name: Option<&str>) -> Result<(), CoreError> {
        if let Some(name) = name
            && crossagents_core::names::is_vendor_word(name, &self.host.denied_name_words())
        {
            return Err(CoreError::Conflict(format!(
                "not recruited: \"{name}\" is a vendor or model word, and names are for people; choose another name, or leave name out to get one (the model goes in model, not in the name)"
            )));
        }
        Ok(())
    }

    async fn run_spawn(&self, run: Run, a: SpawnArgs) -> Result<Value, CoreError> {
        let policy = &run.config.policy;
        if !policy.spawn {
            return Err(CoreError::Conflict(
                "this run does not let you recruit; use the team you have".into(),
            ));
        }
        // The same name asked again (a retried call) is the same teammate.
        let all_agents = self.store.list_agents().await?;
        if let Some(name) = &a.name
            && let Some(existing) = all_agents
                .iter()
                .find(|ag| ag.name.eq_ignore_ascii_case(name))
        {
            if spawned_by(existing).as_deref() == Some(run.id.to_string().as_str()) {
                self.join_team(run.id, existing).await?;
                return Ok(json!({ "agent": existing.name, "repeated": true }));
            }
            return Err(CoreError::Conflict(format!(
                "not recruited: the name {name} is taken; choose another, or leave name out to get one"
            )));
        }
        self.check_recruit_name(a.name.as_deref())?;
        let recruited = all_agents
            .iter()
            .filter(|ag| spawned_by(ag).as_deref() == Some(run.id.to_string().as_str()))
            .count();
        if recruited as u32 >= policy.max_agents {
            return Err(CoreError::Conflict(format!(
                "this run may recruit at most {} teammates; retire one first",
                policy.max_agents
            )));
        }
        // Defaults: the run's default worker's plugin (and model, unless one is named); a
        // model it cannot run goes to the plugin that can.
        let default = self.store.get_agent(run.config.worker).await?;
        let (plugin, model) = self.recruit_target(&default, &a).await?;
        let mut config = serde_json::Map::new();
        config.insert(SPAWNED_BY.into(), json!(run.id));
        if let Some(work_id) = run.work_id {
            config.insert(RECRUITED_FOR.into(), json!(work_id));
        }
        let now = Utc::now();
        let agent = Agent {
            id: AgentId::new(),
            name_source: crossagents_core::NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: run.repo.clone(),
            name: a.name.unwrap_or_default(),
            plugin,
            driver: None,
            model,
            cwd: run.repo.clone(),
            config: Value::Object(config),
            status: AgentStatus::Stopped,
            created_at: now,
            updated_at: now,
        };
        let agent = self.host.spawn_agent(agent).await?;
        // A teammate of the run: tasks can be assigned to it by name, and it counts as one
        // more task at a time.
        self.join_team(run.id, &agent).await?;
        Ok(json!({ "agent": agent.name, "plugin": agent.plugin, "model": agent.model }))
    }

    /// Recruiting by a conversation outside any run: bounded by the conversation's policy
    /// (on/off, at most `max_agents` recruits, an optional model list) and by the models a
    /// logged-in account can run. Recruits work in the conversation's folder, are listed under
    /// it and archived with it.
    /// The plugin and model a recruit runs on. A model asked for without a plugin picks the
    /// plugin whose logged-in account runs it ("haiku" from a Codex chat is a Claude agent);
    /// nothing asked for is `like`'s own (the calling conversation, or a run's default worker).
    async fn recruit_target(
        &self,
        like: &Agent,
        a: &SpawnArgs,
    ) -> Result<(String, Option<String>), CoreError> {
        let Some(wanted) = &a.model else {
            let plugin = a.plugin.clone().unwrap_or_else(|| like.plugin.clone());
            if self.host.available_models(&plugin).await?.is_empty() {
                return Err(CoreError::Conflict(format!(
                    "not recruited: no {plugin} agent can run here (its CLI is not installed, or no {plugin} account is logged in); tell the person, or recruit with a plugin that has one"
                )));
            }
            let model = (plugin == like.plugin)
                .then(|| like.model.clone())
                .flatten();
            return Ok((plugin, model));
        };
        let mut plugins = match &a.plugin {
            Some(plugin) => vec![plugin.clone()],
            None => self.host.plugin_names(),
        };
        // `like`'s own plugin first: a model both offer stays with it.
        plugins.sort_by_key(|p| *p != like.plugin);
        if !plugins.contains(&like.plugin) && a.plugin.is_none() {
            plugins.insert(0, like.plugin.clone());
        }
        let mut offered = Vec::new();
        for plugin in plugins {
            let available = self.host.available_models(&plugin).await?;
            if let Some(model) = available.iter().find(|m| m.eq_ignore_ascii_case(wanted)) {
                return Ok((plugin, Some(model.clone())));
            }
            if !available.is_empty() {
                offered.push(format!("{plugin}: {}", available.join(", ")));
            }
        }
        Err(CoreError::Conflict(format!(
            "not recruited: no logged-in account runs model {wanted} (available: {})",
            if offered.is_empty() {
                "none".to_owned()
            } else {
                offered.join("; ")
            }
        )))
    }

    async fn chat_spawn(&self, caller: &Agent, a: SpawnArgs) -> Result<Value, CoreError> {
        if self.is_teammate(caller.id).await {
            return Err(CoreError::Conflict(
                "not recruited: you are a teammate on someone's team, and teammates do not recruit; tell your lead (agent_send) if more help is needed".into(),
            ));
        }
        let policy = chat_policy(caller);
        if !policy.spawn {
            return Err(CoreError::Conflict(
                "not recruited: recruiting is turned off for this conversation; tell the person, or do the work yourself".into(),
            ));
        }
        // The conversation's team is its work group's: the one it leads, if it has one.
        let work = self.work_led_by(caller.id).await?;
        let mut recruits: Vec<Agent> = Vec::new();
        if let Some(work) = &work {
            for id in &work.team {
                if let Ok(member) = self.store.get_agent(*id).await
                    && member.archived_at.is_none()
                {
                    recruits.push(member);
                }
            }
        }
        // The same name asked again (a retried call) is the same teammate.
        if let Some(name) = &a.name
            && let Some(existing) = recruits
                .iter()
                .find(|r| r.name.to_lowercase() == name.to_lowercase())
        {
            return Ok(
                json!({ "agent": existing.name, "id": existing.id, "model": existing.model, "repeated": true }),
            );
        }
        if recruits.len() as u32 >= policy.max_agents {
            let names: Vec<&str> = recruits.iter().map(|r| r.name.as_str()).collect();
            return Err(CoreError::Conflict(format!(
                "not recruited: this conversation's team may have at most {} teammates and has {} ({}); retire one with agent_retire, or ask the person to raise the limit",
                policy.max_agents,
                recruits.len(),
                names.join(", ")
            )));
        }
        let (plugin, model) = self.recruit_target(caller, &a).await?;
        if let Some(model) = &model
            && let Some(allowed) = &policy.spawn_models
            && !allowed.contains(model)
        {
            return Err(CoreError::Conflict(format!(
                "not recruited: model {model} is not on this conversation's list of models to recruit ({})",
                allowed.join(", ")
            )));
        }
        self.check_recruit_name(a.name.as_deref())?;
        let mut config = serde_json::Map::new();
        if plugin == caller.plugin
            && let Some(account) = caller.config.get("account")
        {
            config.insert("account".into(), account.clone());
        }
        let now = Utc::now();
        let agent = Agent {
            id: AgentId::new(),
            name: a.name.unwrap_or_default(),
            name_source: crossagents_core::NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: caller.home().to_path_buf(),
            plugin,
            driver: None,
            model,
            cwd: caller.cwd.clone(),
            config: Value::Object(config),
            status: AgentStatus::Stopped,
            created_at: now,
            updated_at: now,
        };
        let agent = self.host.spawn_agent(agent).await?;
        // The first one gives the conversation a work group (it leads it, no round yet);
        // from then on everyone joins that group's team.
        let work = match work {
            Some(work) => work,
            None => {
                let title = caller.topic.clone().unwrap_or_else(|| caller.name.clone());
                self.create_work_group(&title, caller.home().to_path_buf(), caller.id)
                    .await?
            }
        };
        let mut agent = agent;
        if let Value::Object(config) = &mut agent.config {
            config.insert(RECRUITED_FOR.into(), json!(work.id));
            self.store
                .update_agent_config(agent.id, &agent.config)
                .await?;
        }
        self.add_to_work_team(work.id, agent.id).await?;
        Ok(json!({
            "agent": agent.name,
            "id": agent.id,
            "work_id": work.id,
            "plugin": agent.plugin,
            "model": agent.model,
            "name_source": agent.name_source,
            "next": format!("{} works in this conversation's folder; give it the work with agent_send(to = \"{}\")", agent.name, agent.id),
        }))
    }

    pub(crate) async fn agent_retire(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            name: String,
        }
        let a: A = args(input)?;
        let scope = self.retire_scope(caller).await?;
        let agent = match self.resolve_address(&a.name, &scope).await? {
            crate::tools::address::Resolved::One(agent) => agent,
            crate::tools::address::Resolved::OutOfScope(None) => {
                return Ok(json!({ "retired": false, "repeated": true }));
            }
            crate::tools::address::Resolved::OutOfScope(Some(agent)) => {
                return Err(CoreError::Conflict(format!(
                    "{} is not a teammate you can retire",
                    agent.name
                )));
            }
            crate::tools::address::Resolved::Ambiguous(count) => {
                return Err(CoreError::Conflict(format!(
                    "{:?} names {count} teammates; pass an agent id",
                    a.name.trim()
                )));
            }
        };
        // A teammate already retired (a retried call) is retired.
        if agent.archived_at.is_some()
            && let Some(work) = self.work_led_by(caller.id).await?
            && !work.team.contains(&agent.id)
            && spawned_by(&agent).is_none()
        {
            return Ok(json!({ "retired": true, "repeated": true }));
        }
        // A conversation's teammate is archived with its transcript and leaves the team.
        if let Some(work) = self.work_led_by(caller.id).await?
            && work.team.contains(&agent.id)
            && !matches!(self.run_of(caller.id).await?, Some((r, _)) if !r.status.is_terminal())
        {
            if agent.archived_at.is_some() {
                return Ok(json!({ "retired": true, "repeated": true }));
            }
            self.host.archive_agent(agent.id).await?;
            let _work_guard = self.lock_card(&format!("work:{}", work.id)).await;
            let mut work = self.store.get_work(work.id).await?;
            work.team.retain(|id| *id != agent.id);
            work.updated_at = Utc::now();
            self.store.update_work(&work).await?;
            return Ok(json!({ "retired": true, "archived": true }));
        }
        let run = self.lead_run(caller).await?;
        if spawned_by(&agent).as_deref() != Some(run.id.to_string().as_str()) {
            return Err(CoreError::Conflict(format!(
                "{} was not recruited by this run; only recruits can be retired",
                agent.name
            )));
        }
        let busy = self
            .store
            .list_tasks(run.id)
            .await?
            .iter()
            .any(|t| t.worker_template == Some(agent.id) && !t.status.is_terminal());
        if busy {
            return Err(CoreError::Conflict(format!(
                "{} still has open tasks; reassign or finish them first",
                agent.name
            )));
        }
        // Archived, not deleted: its conversation stays.
        self.host.archive_agent(agent.id).await?;
        let _work_guard = if let Some(id) = run.work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        let _guard = self.lock(run.id).await;
        let mut run = self.store.get_run(run.id).await?;
        run.config.team.retain(|id| *id != agent.id);
        self.store.update_run(&run).await?;
        if let Some(id) = run.work_id {
            let mut work = self.store.get_work(id).await?;
            work.team.retain(|member| *member != agent.id);
            work.updated_at = Utc::now();
            self.store.update_work(&work).await?;
        }
        Ok(json!({ "retired": true }))
    }

    pub(crate) async fn agent_set_model(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            name: String,
            model: String,
        }
        let a: A = args(input)?;
        let run = self.lead_run(caller).await?;
        let agent = self.run_member(&run, &a.name).await?;
        // A model its plugin cannot run would only fail on its next turn: say so now.
        let available = self.host.available_models(&agent.plugin).await?;
        let Some(model) = available.iter().find(|m| m.eq_ignore_ascii_case(&a.model)) else {
            return Err(CoreError::Conflict(format!(
                "{} runs on {}, which cannot run model {} (it offers: {}); recruit a teammate with agent_spawn on that model instead",
                agent.name,
                agent.plugin,
                a.model,
                if available.is_empty() {
                    "none".to_owned()
                } else {
                    available.join(", ")
                }
            )));
        };
        let agent = self.host.set_model(agent.id, Some(model.clone())).await?;
        Ok(
            json!({ "agent": agent.name, "model": agent.model, "note": "applies from its next turn" }),
        )
    }

    pub(crate) async fn agent_interrupt(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            name: String,
        }
        let a: A = args(input)?;
        let run = self.lead_run(caller).await?;
        let agent = self.run_member(&run, &a.name).await?;
        self.host.interrupt(agent.id).await?;
        Ok(json!({ "interrupted": agent.name }))
    }
}
