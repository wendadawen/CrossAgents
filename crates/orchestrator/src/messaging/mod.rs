//! Identity, messaging, reminders and watches: the tools every
//! agent has. The hub only delivers and records; what a message says is the sender's.

mod alerts;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentKey, ClaimRole, CoreError, Envelope, MessageId, MessageSource, Run, Task,
    TaskId, TaskStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::Orchestrator;

/// Identical messages to the same recipient within this window are sent once.
const DEDUP_WINDOW: Duration = Duration::from_secs(60);
/// How long idempotency keys and sent-message records are kept.
const KEEP: Duration = Duration::from_secs(3600);

/// Permission groups. Until tasks name their issuers (H1-3) they
/// follow the role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Everyone,
    Lead,
    Assignee,
    Reviewer,
    /// A conversation of its own (not a run's lead, not on anyone's team): may recruit
    /// teammates for itself, within its policy.
    Conversation,
    /// A finished run's lead can start its next round without holding a claim.
    ContinueRun,
}

impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Self::Everyone => "everyone",
            Self::Lead => "lead",
            Self::Assignee => "assignee",
            Self::Reviewer => "reviewer",
            Self::Conversation => "conversation",
            Self::ContinueRun => "continue_run",
        }
    }
}

/// The agent's groups; `held` is the role a run holds it in now, if any. Run tools come
/// strictly from the active claim; conversations outside a run carry `Group::Conversation`.
/// `Orchestrator::groups` also grants a finished lead the separate continuation permission.
pub fn groups_of(agent: &Agent, held: Option<ClaimRole>) -> Vec<Group> {
    let mut groups = vec![Group::Everyone];
    let conversation = agent.config.get("spawned_by_run").is_none();
    let role = match held {
        Some(ClaimRole::Lead) => Some(Group::Lead),
        Some(ClaimRole::Worker) => Some(Group::Assignee),
        Some(ClaimRole::Reviewer) => Some(Group::Reviewer),
        None => None,
    };
    groups.extend(role);
    if conversation {
        groups.push(Group::Conversation);
    }
    groups
}

impl Orchestrator {
    /// [`groups_of`], with the role a run holds the agent in now.
    pub async fn groups(&self, agent: &Agent) -> Vec<Group> {
        let held = match self.store.claim_of(agent.id).await {
            Ok(claim) => claim.map(|c| c.role),
            Err(err) => {
                tracing::warn!(agent = %agent.id, error = %err, "cannot read the agent's claim");
                return groups_of(agent, None);
            }
        };
        let mut groups = groups_of(agent, held);
        // A teammate on someone's team is not a conversation of its own: no run tools and no
        // recruiting outside a claim.
        if held.is_none() && self.is_teammate(agent.id).await {
            return vec![Group::Everyone];
        }
        if held.is_none() {
            match self.run_of(agent.id).await {
                Ok(Some((run, _))) if run.planner == agent.id && run.status.is_terminal() => {
                    groups.push(Group::ContinueRun);
                }
                Err(err) => {
                    tracing::warn!(agent = %agent.id, error = %err, "cannot read the agent's run");
                }
                _ => {}
            }
        }
        groups
    }
}

/// Memory for retries: idempotency keys, recent messages, and who sent what.
#[derive(Default)]
pub(crate) struct MessagingState {
    /// (sender, key) -> the first call's result.
    keys: HashMap<(AgentId, String), (Instant, Value)>,
    /// (sender, recipient, text) -> the message sent.
    recent: HashMap<(AgentId, AgentId, String), (Instant, MessageId)>,
    /// message -> (sender, recipient), for withdrawing.
    sent: HashMap<MessageId, (Instant, AgentId, AgentId)>,
}

impl MessagingState {
    fn prune(&mut self) {
        let now = Instant::now();
        self.keys.retain(|_, (at, _)| now - *at < KEEP);
        self.recent.retain(|_, (at, _)| now - *at < DEDUP_WINDOW);
        self.sent.retain(|_, (at, _, _)| now - *at < KEEP);
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum To {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct SendArgs {
    /// Left out with `reply_to`: the reply goes to whoever sent that message.
    #[serde(default)]
    to: Option<To>,
    text: String,
    #[serde(default)]
    reply_to: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    now: bool,
    #[serde(default)]
    idempotency_key: Option<String>,
}

fn parse_message_id(raw: &str) -> Result<MessageId, CoreError> {
    raw.trim()
        .parse()
        .map_err(|_| CoreError::Conflict(format!("invalid message id {raw:?}")))
}


fn task_brief(task: &Task) -> Value {
    json!({ "task_id": task.id, "key": task.key, "title": task.title, "status": task.status })
}

fn ended(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Merged | TaskStatus::Failed | TaskStatus::Cancelled
    )
}

impl Orchestrator {
    /// The run an agent belongs to now: the one it plans, else the one with a task it works
    /// on or reviews. Active runs first.
    pub(crate) async fn run_of(
        &self,
        agent: AgentId,
    ) -> Result<Option<(Run, Vec<Task>)>, CoreError> {
        let mut found = None;
        for run in self.store().list_runs().await? {
            let tasks = self.store().list_tasks(run.id).await?;
            let member = run.planner == agent
                || tasks
                    .iter()
                    .any(|t| t.assignee == Some(agent) || t.reviewer == Some(agent));
            if !member {
                continue;
            }
            let active = !matches!(
                run.status,
                crossagents_core::RunStatus::Completed
                    | crossagents_core::RunStatus::Failed
                    | crossagents_core::RunStatus::Cancelled
            );
            if active {
                return Ok(Some((run, tasks)));
            }
            found.get_or_insert((run, tasks));
        }
        Ok(found)
    }

    pub(crate) async fn whoami(
        &self,
        caller: &Agent,
        tools: Vec<String>,
    ) -> Result<Value, CoreError> {
        let run = self.run_of(caller.id).await?;
        let (run_json, assigned, issued) = match &run {
            Some((run, tasks)) => (
                json!({ "run_id": run.id, "title": run.title, "status": run.status,
                    "continuation": run.continuation, "continuation_policy": run.config.policy.continuation }),
                tasks
                    .iter()
                    .filter(|t| t.assignee == Some(caller.id) || t.reviewer == Some(caller.id))
                    .map(task_brief)
                    .collect::<Vec<_>>(),
                if run.planner == caller.id {
                    tasks.iter().map(task_brief).collect()
                } else {
                    Vec::new()
                },
            ),
            None => (Value::Null, Vec::new(), Vec::new()),
        };
        let relations = crate::relations::Relations::of(self.store().as_ref()).await?;
        let mine = relations.json(caller.id);
        Ok(json!({
            "name": caller.name,
            "groups": self.groups(caller).await.iter().map(|g| g.name()).collect::<Vec<_>>(),
            "plugin": caller.plugin,
            "model": caller.model,
            "cwd": caller.cwd,
            "run": run_json,
            "tasks_assigned": assigned,
            "tasks_issued": issued,
            "now": mine["now"],
            "tools": tools,
        }))
    }

    /// Current task keys by agent, across active runs.
    pub(crate) async fn current_tasks(&self) -> Result<HashMap<AgentId, Vec<String>>, CoreError> {
        let mut by_agent: HashMap<AgentId, Vec<String>> = HashMap::new();
        for run in self.store().list_runs().await? {
            for task in self.store().list_tasks(run.id).await? {
                if ended(task.status) {
                    continue;
                }
                for agent in [task.assignee, task.reviewer].into_iter().flatten() {
                    by_agent.entry(agent).or_default().push(task.key.clone());
                }
            }
        }
        Ok(by_agent)
    }

    /// Every agent in the lists, then the archived sessions of the caller's workspace (most
    /// recent first, at most a dozen): each with its state (idle, busy and where, archived)
    /// and its last execution.
    pub(crate) async fn agent_list(&self, caller: &Agent) -> Result<Value, CoreError> {
        let tasks = self.current_tasks().await?;
        let sessions = self.workspace_sessions(caller.home(), None).await?;
        let run = self
            .run_of(caller.id)
            .await?
            .map(|(run, _)| run)
            .filter(|run| !run.status.is_terminal());
        let about = |id: AgentId| sessions.iter().find(|s| s.agent.id == id).map(|s| s.json());
        let everyone = self.store().list_agents().await?;
        let relations = crate::relations::Relations::of(self.store().as_ref()).await?;
        let mut agents: Vec<Value> = Vec::new();
        for a in everyone {
            if a.archived_at.is_some() {
                continue;
            }
            let held = match self.store().claim_of(a.id).await? {
                Some(claim) => Some(self.held_by(&a, &claim).await),
                None => None,
            };
            let session = about(a.id);
            let rel = relations.json(a.id);
            agents.push({
                json!({
                    "name": a.name,
                    "id": a.id,
                    "status": a.status,
                    "activity": self.running.lock().unwrap().activity.of(a.id, Utc::now()),
                    "plugin": a.plugin,
                    "model": a.model,
                    "unguarded": crate::approval::unguarded(&a, run.as_ref().map(|r| &r.config.policy)),
                    "unusable": crate::approval::unusable_for(self.store().as_ref(), &a, run.as_ref().map(|r| &r.config.policy)).await?,
                    "current_tasks": tasks.get(&a.id).cloned().unwrap_or_default(),
                    "home": a.home(),
                    "state": if held.is_some() { "busy" } else { "idle" },
                    "busy_with": held,
                    "last_execution": session.and_then(|s| s["last_execution"].as_str().map(str::to_owned)),
                    "now": rel["now"],
                })
            });
        }
        for s in sessions
            .iter()
            .filter(|s| s.state == "archived")
            .take(crate::sessions::KICKOFF_SESSIONS)
        {
            let mut entry = s.json();
            entry["id"] = json!(s.agent.id);
            entry["unusable"] = json!(
                crate::approval::unusable_for(
                    self.store().as_ref(),
                    &s.agent,
                    run.as_ref().map(|r| &r.config.policy)
                )
                .await?
            );
            entry["unguarded"] = json!(crate::approval::unguarded(
                &s.agent,
                run.as_ref().map(|r| &r.config.policy)
            ));
            entry["note"] = json!("archived: assign with fresh: false and restore: true to use it");
            agents.push(entry);
        }
        Ok(json!({ "agents": agents }))
    }

    /// The agent `name` (or id) addresses. An unknown name says who is there now: names
    /// change, and an agent may still use one it learned earlier in its conversation.
    async fn recipient(&self, caller: &Agent, name: &str) -> Result<Agent, CoreError> {
        match self.store().get_agent(&AgentKey::parse(name)).await {
            Err(CoreError::NotFound { .. }) => {
                let names: Vec<String> = self
                    .store()
                    .list_agents()
                    .await?
                    .into_iter()
                    .filter(|a| a.archived_at.is_none() && a.id != caller.id)
                    .map(|a| a.name)
                    .collect();
                Err(CoreError::NotFound {
                    kind: "agent",
                    id: format!(
                        "{name} (names can change; teammates now: {}. Call agent_list for details, or agent_spawn to recruit one)",
                        if names.is_empty() {
                            "none".to_owned()
                        } else {
                            names.join(", ")
                        }
                    ),
                })
            }
            other => other,
        }
    }

    pub(crate) async fn agent_get(&self, name: &str) -> Result<Value, CoreError> {
        let agent = self.store().get_agent(&AgentKey::parse(name)).await?;
        let tasks = self.current_tasks().await?;
        Ok(json!({
            "name": agent.name,
            "status": agent.status,
            "activity": self.running.lock().unwrap().activity.of(agent.id, Utc::now()),
            "plugin": agent.plugin,
            "driver": agent.driver,
            "model": agent.model,
            "cwd": agent.cwd,
            "current_tasks": tasks.get(&agent.id).cloned().unwrap_or_default(),
            "created_at": agent.created_at,
        }))
    }

    /// `agent_send`: one or more recipients, `@team`, replies, retries collapsed.
    pub(crate) async fn agent_send(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        let a: SendArgs = crate::tools::args(input)?;
        let mut state = self.messaging.lock().await;
        state.prune();
        if let Some(key) = &a.idempotency_key
            && let Some((_, result)) = state.keys.get(&(caller.id, key.clone()))
        {
            let mut result = result.clone();
            result["repeated"] = json!(true);
            return Ok(result);
        }
        drop(state);

        let reply_to = a.reply_to.as_deref().map(parse_message_id).transpose()?;
        let names = match a.to {
            Some(To::One(name)) if name == "@team" => self.team_names(caller).await?,
            Some(To::One(name)) => vec![name],
            Some(To::Many(names)) => names,
            None => match reply_to {
                Some(parent) => vec![self.sender_of(caller, parent).await?.id.to_string()],
                None => {
                    return Err(CoreError::Conflict(
                        "say who it is for: `to`, or `reply_to` with the id of the message you answer".into(),
                    ));
                }
            },
        };
        if names.is_empty() {
            return Err(CoreError::Conflict(
                "no recipients (@team is empty outside a run)".into(),
            ));
        }
        // A reply to the message that carried a task question answers it.
        if let Some(parent) = reply_to {
            self.reply_closes_question(caller, parent).await;
        }
        let task = match &a.task {
            Some(key) => Some(self.find_task(caller, key).await?),
            None => None,
        };
        // A message about a task still comes from the agent; the task is context.
        let from = MessageSource::Agent {
            agent_id: caller.id,
        };
        // The id is in the header so the recipient can answer with `reply_to` alone.
        let header = |id: MessageId| match &task {
            Some(task) => format!(
                "Message from {} about #{} (id {id}):",
                caller.name, task.key
            ),
            None => format!("Message from {} (id {id}):", caller.name),
        };
        let mut sent = Vec::new();
        let mut repeated = true;
        for name in names {
            let target = self.recipient(caller, &name).await?;
            if target.id == caller.id {
                return Err(CoreError::Conflict("you cannot message yourself".into()));
            }
            self.not_a_namesake(caller, &name, &target).await?;
            let mut state = self.messaging.lock().await;
            let dedup = (caller.id, target.id, a.text.clone());
            if let Some((_, id)) = state.recent.get(&dedup) {
                sent.push(json!({ "to": name, "message_id": id }));
                continue;
            }
            repeated = false;
            let id = MessageId::new();
            let envelope = Envelope {
                id,
                from: from.clone(),
                text: format!("{}\n{}", header(id), a.text),
                reply_to,
                attachments: Vec::new(),
            };
            state.recent.insert(dedup, (Instant::now(), id));
            state
                .sent
                .insert(id, (Instant::now(), caller.id, target.id));
            drop(state);
            let host = self.host.clone();
            let now = a.now;
            tokio::spawn(async move {
                if let Err(err) = host.send_envelope(target.id, envelope, now).await {
                    tracing::warn!(agent = %target.id, error = %err, "cannot deliver message");
                }
            });
            sent.push(json!({ "to": name, "message_id": id }));
        }
        let result = json!({ "messages": sent, "repeated": repeated });
        if let Some(key) = a.idempotency_key {
            self.messaging
                .lock()
                .await
                .keys
                .insert((caller.id, key), (Instant::now(), result.clone()));
        }
        Ok(result)
    }

    /// Who sent `parent` to the caller, for a reply that leaves out `to`.
    async fn sender_of(&self, caller: &Agent, parent: MessageId) -> Result<Agent, CoreError> {
        let mut state = self.messaging.lock().await;
        state.prune();
        let sender = match state.sent.get(&parent) {
            Some((_, from, to)) if *to == caller.id => *from,
            _ => {
                return Err(CoreError::Conflict(format!(
                    "message {parent} is not one a teammate sent you in the last hour: give `to` as well"
                )));
            }
        };
        drop(state);
        self.store().get_agent(&AgentKey::Id(sender)).await
    }

    /// Refuses a name that only looks like the teammate who is talking to the caller: `Pia`
    /// when `Pia 4` sent the message and the caller never exchanged one with `Pia` itself.
    /// The message would reach another agent, silently.
    async fn not_a_namesake(
        &self,
        caller: &Agent,
        name: &str,
        target: &Agent,
    ) -> Result<(), CoreError> {
        if name.trim() == target.id.to_string() {
            return Ok(());
        }
        let mut state = self.messaging.lock().await;
        state.prune();
        let mut talked_with = false;
        let mut senders = Vec::new();
        for (_, from, to) in state.sent.values() {
            if (*from == caller.id && *to == target.id) || (*from == target.id && *to == caller.id)
            {
                talked_with = true;
            } else if *to == caller.id && !senders.contains(from) {
                senders.push(*from);
            }
        }
        drop(state);
        if talked_with {
            return Ok(());
        }
        let prefix = format!("{} ", target.name);
        for sender in senders {
            let Ok(sender) = self.store().get_agent(&AgentKey::Id(sender)).await else {
                continue;
            };
            if sender.name.starts_with(&prefix) {
                return Err(CoreError::Conflict(format!(
                    "\"{name}\" is not {sender}, who messaged you: {target} is another agent. To answer {sender}, send to \"{sender}\" (or give reply_to alone); to reach {target}, address it by id {id}.",
                    sender = sender.name,
                    target = target.name,
                    id = target.id,
                )));
            }
        }
        Ok(())
    }

    /// Everyone in the caller's run but the caller, by name.
    async fn team_names(&self, caller: &Agent) -> Result<Vec<String>, CoreError> {
        let Some((run, tasks)) = self.run_of(caller.id).await? else {
            return Ok(Vec::new());
        };
        let mut ids = vec![run.planner];
        for task in &tasks {
            ids.extend([task.assignee, task.reviewer].into_iter().flatten());
        }
        let mut names = Vec::new();
        for id in ids {
            if id == caller.id {
                continue;
            }
            if let Ok(agent) = self.store().get_agent(&AgentKey::Id(id)).await
                && !names.contains(&agent.name)
            {
                names.push(agent.name);
            }
        }
        Ok(names)
    }

    /// A task by id, or by key (`auth` or `#auth`) in the caller's run.
    pub(crate) async fn find_task(&self, caller: &Agent, key: &str) -> Result<Task, CoreError> {
        let key = key.trim().trim_start_matches('#');
        if let Ok(id) = key.parse::<TaskId>() {
            return self.store().get_task(id).await;
        }
        let Some((_, tasks)) = self.run_of(caller.id).await? else {
            return Err(CoreError::NotFound {
                kind: "task",
                id: key.to_owned(),
            });
        };
        tasks
            .into_iter()
            .find(|t| t.key == key)
            .ok_or_else(|| CoreError::NotFound {
                kind: "task",
                id: key.to_owned(),
            })
    }

    pub(crate) async fn message_withdraw(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            message_id: String,
        }
        let a: A = crate::tools::args(input)?;
        let id = parse_message_id(&a.message_id)?;
        let recipient = match self.messaging.lock().await.sent.get(&id) {
            Some((_, sender, recipient)) if *sender == caller.id => *recipient,
            Some(_) => return Err(CoreError::Conflict("that message is not yours".into())),
            None => {
                return Err(CoreError::Conflict(
                    "unknown message (only messages you sent in the last hour can be withdrawn)"
                        .into(),
                ));
            }
        };
        self.host.withdraw(recipient, id).await?;
        Ok(json!({ "withdrawn": true }))
    }
}
