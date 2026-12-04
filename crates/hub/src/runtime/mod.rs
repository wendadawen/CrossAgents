//! Live agent sessions: start, deliver messages one turn at a time, cancel, stop, and turn
//! what happens inside a session into events.

mod archive;
pub(crate) mod collab;
mod controls;
mod delivery;
pub(crate) mod event_log;
mod inbox;
mod lifecycle;
pub(crate) mod mcp_evidence;
pub(crate) mod notice_loop;
mod notices;
mod recovery;
mod replies;
mod resume;
pub(crate) mod rounds;
mod routing;
mod rules;
mod segment;
mod stream;
mod stream_coalesce;
mod stream_inject;
mod stream_rules;
mod tool_evidence;
pub(crate) mod transcript;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossagents_core::{
    Agent, AgentId, AgentStatus, AttachmentSupport, Capabilities, CoreError, EventBus, EventKind,
    MessageId, SessionDomain, SessionEvent, StopReason, Store,
};
use crossagents_plugins::PluginRegistry;
use tokio::sync::{Mutex, RwLock, mpsc};

/// The agent config key that says its next session starts fresh ([`Runtime::renew`]). Unlike
/// [`crossagents_core::CONTEXT_LOST`] it is not a warning: starting a round is not a loss.
use crossagents_core::NEW_SESSION;

use inbox::{ClientLog, Inbox};
use lifecycle::Live;
use notices::NoticeState;

pub(crate) use inbox::{Delivery, SteerFailure};
pub(crate) use lifecycle::{SessionExtras, SessionSetup};
use crossagents_core::tool_lifecycle::SessionInstanceId;

/// The physical session association established by the runtime. A reused credential
/// after a failed launch cannot distinguish the two possible processes.
pub(crate) enum McpSessionBinding {
    Opened(SessionInstanceId),
    Adopted(SessionInstanceId),
    ReusedAfterFailedLaunch,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct AgentToken {
    pub agent: AgentId,
    pub work: Option<crossagents_core::WorkId>,
    pub execution: Option<TokenExecution>,
    #[serde(default)]
    pub session_instance_id: Option<SessionInstanceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TokenExecution {
    run: crossagents_core::RunId,
    task: Option<crossagents_core::TaskId>,
    role: crossagents_core::ClaimRole,
    since: chrono::DateTime<chrono::Utc>,
}

impl From<&crossagents_core::AgentClaim> for TokenExecution {
    fn from(claim: &crossagents_core::AgentClaim) -> Self {
        Self { run: claim.run_id, task: claim.task_id, role: claim.role, since: claim.since }
    }
}

impl AgentToken {
    /// A solo session's credential carries only the platform browser capability. A team
    /// credential is bound to its owning work and execution. Neither can enter the other domain.
    pub(crate) fn matches_session(
        &self,
        domain: SessionDomain,
        work: Option<crossagents_core::WorkId>,
        claim: Option<&crossagents_core::AgentClaim>,
    ) -> bool {
        match domain {
            SessionDomain::Solo => {
                self.work.is_none()
                    && self.execution.is_none()
                    && work.is_none()
                    && claim.is_none()
            }
            SessionDomain::Team => work.is_some() && self.work == work && self.matches_claim(claim),
        }
    }

    pub(crate) fn matches_claim(&self, claim: Option<&crossagents_core::AgentClaim>) -> bool {
        let current = claim.map(TokenExecution::from);
        if self.execution == current {
            return true;
        }
        // A physical lead session can remain open between rounds, with only work-group
        // permissions. A new execution receives a new token when that session renews.
        current.is_none() && self.execution.is_some_and(|execution| {
            execution.role == crossagents_core::ClaimRole::Lead && execution.task.is_none()
        })
    }
}

/// Tokens identifying agents to the `/v1/me` API. One per live session. Kept in a file
/// when given one: the tools of an agent taken over by the next hub keep their token.
#[derive(Default)]
pub(crate) struct AgentTokens {
    by_token: RwLock<HashMap<String, AgentToken>>,
    write_lock: Mutex<()>,
    file: Option<PathBuf>,
}

impl AgentTokens {
    /// Tokens kept in `file`, starting with the ones a previous hub left there.
    pub(crate) fn load(file: PathBuf) -> Self {
        let bytes = std::fs::read(&file).unwrap_or_default();
        let by_token = serde_json::from_slice(&bytes).unwrap_or_default();
        Self {
            by_token: RwLock::new(by_token),
            write_lock: Mutex::new(()),
            file: Some(file),
        }
    }

    async fn save(&self) {
        let Some(file) = &self.file else { return };
        let _write = self.write_lock.lock().await;
        let text = {
            let map = self.by_token.read().await;
            serde_json::to_string(&*map).unwrap_or_default()
        };
        if let Err(err) = crate::write_private(file, &text) {
            tracing::warn!(error = %err, "cannot save agent tokens");
        }
    }

    /// Issues a fresh token for `agent`, revoking its previous one.
    pub(crate) async fn issue(&self, agent: AgentId, work: Option<crossagents_core::WorkId>, claim: Option<&crossagents_core::AgentClaim>) -> String {
        let token = format!(
            "ca-agent-{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        {
            let mut map = self.by_token.write().await;
            map.retain(|_, identity| identity.agent != agent);
            map.insert(token.clone(), AgentToken { agent, work, execution: claim.map(TokenExecution::from), session_instance_id: None });
        }
        self.save().await;
        token
    }

    async fn bind_mcp_session(&self, token: &str, binding: McpSessionBinding) {
        {
            let mut map = self.by_token.write().await;
            let Some(identity) = map.get_mut(token) else { return };
            identity.session_instance_id = match binding {
                McpSessionBinding::Opened(instance) => Some(instance),
                McpSessionBinding::Adopted(instance) => identity.session_instance_id.filter(|current| *current == instance),
                McpSessionBinding::ReusedAfterFailedLaunch => None,
            };
        }
        self.save().await;
    }

    /// Snapshot inherited credentials before recovery starts new processes.
    pub(crate) async fn inherited(&self) -> HashSet<String> {
        self.by_token.read().await.keys().cloned().collect()
    }

    /// Revoke inherited credentials whose process could not be adopted. Recovery may
    /// already have opened new sessions; their newly issued tokens are untouched.
    pub(crate) async fn retain_adopted(&self, inherited: &HashSet<String>, adopted: &HashSet<AgentId>) {
        {
            let mut map = self.by_token.write().await;
            map.retain(|token, identity| {
                !inherited.contains(token) || adopted.contains(&identity.agent)
            });
        }
        self.save().await;
    }

    pub(crate) async fn credential(&self, token: &str) -> Option<AgentToken> {
        self.by_token.read().await.get(token).copied()
    }

    async fn for_agent(
        &self,
        agent: AgentId,
        domain: SessionDomain,
        work: Option<crossagents_core::WorkId>,
        claim: Option<&crossagents_core::AgentClaim>,
    ) -> Option<String> {
        self.by_token.read().await.iter().find_map(|(token, identity)| {
            (identity.agent == agent && identity.matches_session(domain, work, claim))
                .then(|| token.clone())
        })
    }

    async fn revoke(&self, token: &str) {
        let removed = self.by_token.write().await.remove(token).is_some();
        if removed {
            self.save().await;
        }
    }

    async fn revoke_agent(&self, agent: AgentId) {
        {
            let mut map = self.by_token.write().await;
            map.retain(|_, identity| identity.agent != agent);
        }
        self.save().await;
    }

    pub(crate) async fn agent(&self, token: &str) -> Option<AgentId> {
        self.credential(token).await.map(|identity| identity.agent)
    }
}

type LiveMap = Arc<Mutex<HashMap<AgentId, Arc<Live>>>>;

pub(crate) struct Runtime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    bus: Arc<EventBus>,
    plugins: PluginRegistry,
    setup: Option<Arc<dyn SessionSetup>>,
    live: LiveMap,
    /// Serializes start/stop per agent without blocking other agents.
    locks: Mutex<HashMap<AgentId, Arc<Mutex<()>>>>,
    /// Pending notices: what is recorded, what is queued as a wake, and what a turn is reading.
    notice_state: Arc<NoticeState>,
    /// What changed about the agent that it has not been told yet (its model or effort, its
    /// name), by topic: said at the top of the next message it gets.
    notices: Mutex<HashMap<AgentId, BTreeMap<String, String>>>,
    /// Agents to send back to their workspace once their turn ends ([`Runtime::send_home`]
    /// while they were busy).
    going_home: Mutex<HashSet<AgentId>>,
    /// Agents to archive once their turn ends ([`Runtime::archive_after_turn`] while they were
    /// busy).
    archiving: Mutex<HashSet<AgentId>>,
    /// The queues of agents whose session is starting or was renewed ([`Runtime::renew`]):
    /// their waiting messages go on into the next session, which takes them over in
    /// [`Runtime::install`].
    carried: Mutex<HashMap<AgentId, Arc<Inbox>>>,
    /// Agents whose background `ensure_started` task is currently running, keyed by token.
    starting: std::sync::Mutex<HashMap<AgentId, u64>>,
    starting_seq: AtomicU64,
    /// Answers to teammates that were only written, to forward (crate::runtime::replies).
    replies: std::sync::Mutex<replies::ReplyTracker>,
    /// Each fixed client id's first delivery, by agent: a repeat gets it instead of a new
    /// turn.
    clients: Mutex<ClientLog>,
    generation: AtomicU64,
    /// Where each session's CLI version is recorded as working or broken.
    cli_runs: Option<Arc<crate::plugins::cli_runs::CliRuns>>,
    #[cfg(test)]
    test_driver: Option<Arc<dyn crossagents_core::Driver>>,
}

/// Messages to an agent's event forwarder, kept in order with the session's own events.
enum Control {
    /// The turn loop waits until the forwarder owns this message before invoking
    /// the driver, whose first event may be a synchronous turn boundary.
    TurnStarted(MessageId, tokio::sync::oneshot::Sender<()>),
    /// The turn's outcome, and what it changed when the hub works that out itself; the
    /// forwarder has published all of it once it answers.
    ///
    /// The next turn waits for that answer so its prompt cannot reach the session while
    /// the forwarder is still reading the last turn's output.
    TurnFinished(
        MessageId,
        Result<StopReason, String>,
        Option<String>,
        tokio::sync::oneshot::Sender<()>,
    ),
    /// The session's context was compacted (`Runtime::compact`): stream rules may repeat.
    Compacted,
    Stopped,
    Detached,
}

struct TurnSession {
    runtime: std::sync::Weak<RuntimeInner>,
    id: AgentId,
    generation: u64,
    worker_permission: Option<crossagents_core::driver::WorkerSessionPermission>,
    session: Arc<dyn crossagents_core::DriverSession>,
}

/// A session's event and control channels.
struct Channels {
    /// The account the session's agent runs on, to file the windows its CLI reports under.
    account: Option<String>,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    control_tx: mpsc::UnboundedSender<Control>,
    control_rx: mpsc::UnboundedReceiver<Control>,
    generation: u64,
    credential: Option<String>,
    worker_permission: Option<crossagents_core::driver::WorkerSessionPermission>,
    permissions: Option<Arc<dyn crossagents_core::PermissionHandler>>,
    tool_evidence: tool_evidence::ToolEvidence,
}

/// What a hub start found of the previous hub's agents (see [`Runtime::recover`]).
#[derive(Debug, Default)]
pub(crate) struct Recovery {
    /// Taken over with their processes.
    pub(crate) adopted: Vec<AgentId>,
    /// Their running turn was lost and closed as `interrupted`.
    pub(crate) interrupted: Vec<AgentId>,
    /// Messages that had not started and were queued again.
    pub(crate) requeued: usize,
    /// Runtime hosts nobody claimed, stopped.
    pub(crate) released: usize,
}

impl Runtime {
    pub(crate) fn new(bus: Arc<EventBus>, plugins: PluginRegistry) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                bus,
                plugins,
                setup: None,
                live: LiveMap::default(),
                locks: Mutex::default(),
                notice_state: Arc::new(NoticeState::new()),
                notices: Mutex::default(),
                going_home: Mutex::default(),
                archiving: Mutex::default(),
                carried: Mutex::default(),
                starting: std::sync::Mutex::default(),
                starting_seq: AtomicU64::new(0),
                replies: std::sync::Mutex::default(),
                clients: Mutex::default(),
                generation: AtomicU64::new(0),
                cli_runs: None,
                #[cfg(test)]
                test_driver: None,
            }),
        }
    }

    #[cfg(test)]
    pub(super) fn with_test_driver(mut self, driver: Arc<dyn crossagents_core::Driver>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.test_driver = Some(driver);
        } else {
            panic!("with_test_driver must be called before sharing Runtime");
        }
        self
    }

    fn clone_handle(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Resolves the [`crossagents_core::Driver`] for `agent`.
    async fn resolve_driver(
        &self,
        agent: &Agent,
    ) -> Result<crossagents_plugins::Resolved, CoreError> {
        #[cfg(test)]
        if let Some(driver) = &self.inner.test_driver {
            return Ok(crossagents_plugins::Resolved {
                driver: driver.clone(),
                warning: None,
            });
        }
        self.inner
            .plugins
            .driver(&agent.plugin, agent.driver.as_deref())
    }

    /// Returns the driver kind for `agent`.
    pub(crate) async fn driver_kind(&self, agent: &Agent) -> Option<crossagents_core::DriverKind> {
        self.resolve_driver(agent)
            .await
            .ok()
            .map(|r| r.driver.kind())
    }

    /// Records what each session's CLI version did (`crate::plugins::cli_runs`).
    pub(crate) fn with_cli_runs(
        mut self,
        runs: Arc<crate::plugins::cli_runs::CliRuns>,
    ) -> Result<Self, &'static str> {
        Arc::get_mut(&mut self.inner)
            .ok_or("with_cli_runs must be called before sharing Runtime")?
            .cli_runs = Some(runs);
        Ok(self)
    }

    /// A witness for a session of `agent`, when the runtime records CLI runs and the CLI
    /// it launches reports where it is and its version.
    async fn witness(&self, agent: &Agent) -> Option<crate::plugins::cli_runs::Witness> {
        let runs = self.inner.cli_runs.clone()?;
        let resolved = self
            .inner
            .plugins
            .driver(&agent.plugin, agent.driver.as_deref())
            .ok()?;
        let located = resolved.driver.cli_status().await?.located?;
        let version = located.version?;
        Some(crate::plugins::cli_runs::Witness::new(
            runs,
            agent.plugin.clone(),
            located.path.display().to_string(),
            version,
        ))
    }

    pub(crate) fn with_setup(mut self, setup: Arc<dyn SessionSetup>) -> Result<Self, &'static str> {
        Arc::get_mut(&mut self.inner)
            .ok_or("with_setup must be called before sharing Runtime")?
            .setup = Some(setup);
        Ok(self)
    }

    /// How long a batch of notices waits: `quiet` after the latest, and at most `max` after
    /// the earliest. Defaults are 60s and 180s. Zero wakes on the next check.
    pub(crate) fn with_notice_windows(self, quiet: Duration, max: Duration) -> Self {
        self.inner
            .notice_state
            .quiet_ms
            .store(quiet.as_millis() as u64, Ordering::Relaxed);
        self.inner
            .notice_state
            .max_ms
            .store(max.as_millis() as u64, Ordering::Relaxed);
        self
    }

    pub(crate) fn plugins(&self) -> &PluginRegistry {
        &self.inner.plugins
    }

    fn store(&self) -> &Arc<dyn Store> {
        self.inner.bus.store()
    }

    async fn agent_lock(&self, id: AgentId) -> Arc<Mutex<()>> {
        self.inner.locks.lock().await.entry(id).or_default().clone()
    }

    pub(crate) async fn is_live(&self, id: AgentId) -> bool {
        self.inner.live.lock().await.contains_key(&id)
    }

    /// What the agent's driver can do now: a live session's own
    /// declaration of the files it takes (ACP `promptCapabilities`) overrides the
    /// driver's static answer.
    pub(crate) async fn capabilities(&self, agent: &Agent) -> Option<Capabilities> {
        let resolved = self.resolve_driver(agent).await.ok()?;
        let mut capabilities = resolved.driver.capabilities();
        if let Some(move_cwd) = self
            .inner
            .plugins
            .config(&agent.plugin)
            .and_then(|c| c.move_cwd)
        {
            capabilities.move_cwd = move_cwd;
        }
        let declared = self
            .inner
            .live
            .lock()
            .await
            .get(&agent.id)
            .and_then(|live| live.attachments);
        if let Some(declared) = declared {
            capabilities.attachments = Some(declared);
        }
        Some(capabilities)
    }

    /// What the agent takes as files now: its live session's declaration, else its
    /// driver's static answer. `None`: not known until the agent starts. Upstreams refuse
    /// the kinds it does not take instead of passing a reference the agent cannot use.
    /// Starting an agent whose answer is still unknown (an ACP agent) is what a message
    /// with files would do anyway.
    /// Public chat/start entry requires an actual group for a team session.
    pub(crate) async fn check_session_entry(&self, id: AgentId) -> Result<(), CoreError> {
        if self.store().session_domain(id).await? == crossagents_core::SessionDomain::Team {
            let work = self.store().team_work(id).await?.ok_or_else(|| {
                CoreError::Conflict("create the work group before starting its session".into())
            })?;
            if self.store().get_work(work).await?.archived_at.is_some() {
                return Err(CoreError::Conflict("restore the work group first".into()));
            }
        }
        Ok(())
    }

    pub(crate) async fn attachment_support(
        &self,
        agent: &Agent,
    ) -> Result<Option<AttachmentSupport>, CoreError> {
        let declared = self
            .inner
            .live
            .lock()
            .await
            .get(&agent.id)
            .and_then(|live| live.attachments);
        if declared.is_some() {
            return Ok(declared);
        }
        let Ok(resolved) = self.resolve_driver(agent).await else {
            return Ok(None);
        };
        if let Some(support) = resolved.driver.capabilities().attachments {
            return Ok(Some(support));
        }
        // An ACP driver declares its kinds at initialize. A staged team session can
        // probe capabilities before the group is created, without collaboration credentials.
        let staged = self.store().session_domain(agent.id).await? == crossagents_core::SessionDomain::Team
            && self.store().team_work(agent.id).await?.is_none();
        self.start(agent.id).await?;
        let support = self.inner.live.lock().await.get(&agent.id).and_then(|live| live.attachments);
        if staged {
            self.stop(agent.id).await?;
        }
        Ok(support)
    }
}

async fn publish(bus: &EventBus, kind: EventKind) {
    if let Err(err) = bus.publish(kind).await {
        tracing::error!(error = %err, "cannot publish event");
    }
}

/// Publishes what the session's inbox says now, for a session this forwarder owns: what
/// clients show as "busy"/"next".
async fn announce_inbox(bus: &EventBus, id: AgentId, live: &LiveMap, generation: u64) {
    let live = live.lock().await;
    let delivery = live
        .get(&id)
        .filter(|live| live.generation == generation)
        .map(|live| live.inbox.delivery());
    if let Some((delivery, pending)) = delivery {
        publish(bus, EventKind::AgentDeliveryChanged { id, delivery, pending: Some(pending) }).await;
    }
}

async fn set_status(bus: &EventBus, id: AgentId, to: AgentStatus) {
    let from = match bus.store().get_agent(id).await {
        Ok(agent) => agent.status,
        Err(_) => return, // deleted meanwhile
    };
    if from == to {
        return;
    }
    if let Err(err) = bus.store().update_agent_status(id, to).await {
        tracing::warn!(%id, error = %err, "cannot update agent status");
        return;
    }
    publish(bus, EventKind::AgentStatusChanged { id, from, to }).await;
}
