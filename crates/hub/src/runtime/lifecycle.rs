use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    Agent, AgentId, AgentKey, AgentStatus, AttachmentSupport, CoreError, DriverSession, EventKind,
    McpServerSpec, MessageId, MessageSource, PermissionPolicy, Prompt, RESUME_SESSION,
    SEGMENT_HOME, SegmentHome, SegmentPlan, SegmentSession, SessionEvent, SessionSpec, StopReason,
};
use tokio::sync::mpsc;

use super::controls::{command_of, permission_of};
use super::inbox::Inbox;
use super::{
    Channels, Control, NEW_SESSION, Recovery, Runtime, is_remote_agent, publish, set_status,
};

const OPEN_TIMEOUT: Duration = Duration::from_secs(90);

/// Extra per-session setup supplied by higher layers (collaboration MCP server, role
/// instructions, ...).
#[async_trait]
pub trait SessionSetup: Send + Sync {
    async fn prepare(&self, agent: &Agent) -> Result<SessionExtras, CoreError>;

    /// Only the environment of [`Self::prepare`], for taking a running session over
    /// (nothing new is issued for it).
    async fn environment(&self, agent: &Agent) -> Result<Vec<(String, String)>, CoreError> {
        Ok(self.prepare(agent).await?.env)
    }

    /// How the agent's permission requests are decided: an override of its policy and a
    /// handler. Also for sessions taken over.
    async fn permissions(
        &self,
        _agent: &Agent,
    ) -> (
        Option<PermissionPolicy>,
        Option<Arc<dyn crossagents_core::PermissionHandler>>,
    ) {
        (None, None)
    }

    /// The account the agent runs on and the context windows its CLI reported before on that
    /// account, by model name. Also for sessions taken over.
    async fn context_windows(&self, _agent: &Agent) -> (Option<String>, HashMap<String, u64>) {
        (None, HashMap::new())
    }
}

#[derive(Default, Clone)]
pub struct SessionExtras {
    pub mcp_servers: Vec<McpServerSpec>,
    pub instructions: Option<String>,
    /// Extra environment for the agent process (e.g. its account's home).
    pub env: Vec<(String, String)>,
    /// Overrides the agent's own permission policy (`config.permission`).
    pub permission: Option<PermissionPolicy>,
    /// Decides the session's permission requests.
    pub permissions: Option<Arc<dyn crossagents_core::PermissionHandler>>,
}

pub(super) struct Live {
    pub(super) generation: u64,
    pub(super) session: Arc<dyn DriverSession>,
    pub(super) inbox: Arc<Inbox>,
    pub(super) control: mpsc::UnboundedSender<Control>,
    /// What the session's agent declared it takes as files (ACP `promptCapabilities`);
    /// `None` when only its driver's static answer is known.
    pub(super) attachments: Option<AttachmentSupport>,
    /// The driver can hand a message to the running turn (`DriverSession::steer`).
    pub(super) steer: bool,
}

impl Drop for Live {
    fn drop(&mut self) {
        // Ends the session's turn loop once nobody can deliver to it any more.
        self.inbox.close();
    }
}

/// One agent's unfinished business in the event log.
#[derive(Debug, Default)]
struct Unfinished {
    /// The turn that started and did not end.
    running: Option<MessageId>,
    /// Messages delivered that never started, in order.
    waiting: Vec<(MessageId, Prompt)>,
}

struct StartingGuard {
    inner: Arc<super::RuntimeInner>,
    id: AgentId,
    token: u64,
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        let mut starting = self.inner.starting.lock().unwrap();
        if starting.get(&self.id) == Some(&self.token) {
            starting.remove(&self.id);
        }
    }
}

impl Runtime {
    /// Marks every agent stopped; used at hub start, when no session can be alive.
    pub async fn reset_statuses(&self) -> Result<(), CoreError> {
        for agent in self.store().list_agents().await? {
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        }
        Ok(())
    }

    /// Picks up where the previous hub left off, at hub start before anything else runs: takes over the agent processes it left running in
    /// runtime hosts, closes the turns lost with it as `interrupted`, queues again the
    /// messages that never started, and marks every other agent stopped. `since`: the
    /// event seq to look back from (`None`: nothing to pick up but processes).
    pub async fn recover(self: &Arc<Self>, since: Option<u64>) -> Result<Recovery, CoreError> {
        let discovery = crossagents_drivers::host::discover().await;
        let unfinished = match since {
            Some(since) => self.unfinished(since).await?,
            None => HashMap::new(),
        };
        // A wake that never started is rebuilt from the table. A turn this hub takes over
        // keeps its notices, so poll does not open a second one.
        let keep: Vec<MessageId> = unfinished
            .values()
            .filter_map(|work| work.running)
            .collect();
        if let Err(err) = self.store().release_stranded_notices(&keep).await {
            tracing::warn!(error = %err, "cannot release notices the previous hub left");
        }
        let mut recovery = Recovery::default();
        for agent in self.store().list_agents().await? {
            let running = unfinished.get(&agent.id).and_then(|u| u.running);
            let was_live = matches!(
                agent.status,
                AgentStatus::Idle | AgentStatus::Running | AgentStatus::Starting
            );
            let adopt = was_live
                && !is_remote_agent(&agent)
                && !discovery.live.is_empty()
                && agent.archived_at.is_none();
            if adopt {
                match self.adopt(&agent, running).await {
                    Ok(true) => {
                        recovery.adopted.push(agent.id);
                        continue;
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::warn!(agent = %agent.name, error = %err, "cannot take the agent over");
                    }
                }
            }
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
            if let Some(message_id) = running {
                publish(
                    &self.inner.bus,
                    EventKind::AgentWarning {
                        id: agent.id,
                        message: "the turn was interrupted: its process ended with the previous hub; it is not run again".into(),
                    },
                )
                .await;
                publish(
                    &self.inner.bus,
                    EventKind::AgentTurnCompleted {
                        id: agent.id,
                        message_id,
                        stop_reason: StopReason::Interrupted,
                    },
                )
                .await;
                if let Err(err) = self.store().settle_carried_notices(message_id, false).await {
                    tracing::warn!(%message_id, error = %err, "cannot release notices from an interrupted turn");
                }
                recovery.interrupted.push(agent.id);
            }
        }
        recovery.released = crossagents_drivers::host::release_unclaimed().await.len();
        // Messages that never started go back in line, in the background: their agents
        // start (or resume) as for any message.
        for (id, work) in unfinished {
            if work.waiting.is_empty() {
                continue;
            }
            let Ok(agent) = self.store().get_agent(&AgentKey::Id(id)).await else {
                continue;
            };
            if agent.archived_at.is_some() {
                continue;
            }
            recovery.requeued += work.waiting.len();
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(err) = this.requeue(id, work.waiting).await {
                    tracing::warn!(agent = %agent.name, error = %err, "cannot queue the agent's waiting messages again");
                }
            });
        }
        Ok(recovery)
    }

    /// What every agent left unfinished in the events after `since`: a turn that started
    /// and did not end, messages that never started.
    async fn unfinished(&self, since: u64) -> Result<HashMap<AgentId, Unfinished>, CoreError> {
        let mut out: HashMap<AgentId, Unfinished> = HashMap::new();
        let mut after = since;
        loop {
            let page = self.store().events_since(after, 500).await?;
            let Some(last) = page.last().map(|e| e.seq) else {
                return Ok(out);
            };
            after = last;
            for event in page {
                match event.kind {
                    EventKind::AgentInput {
                        id,
                        message_id,
                        text,
                        attachments,
                        from,
                        ..
                    } => {
                        // A notice wake is rebuilt from the pending table, which survives
                        // restart. Requeueing the message as well would deliver it twice.
                        if from == Some(MessageSource::Notice) {
                            continue;
                        }
                        out.entry(id)
                            .or_default()
                            .waiting
                            .push((message_id, Prompt { text, attachments }));
                    }
                    EventKind::AgentInputUpdated {
                        id,
                        message_id,
                        text,
                    } => {
                        if let Some(waiting) = out
                            .get_mut(&id)
                            .and_then(|u| u.waiting.iter_mut().find(|(m, _)| *m == message_id))
                        {
                            waiting.1.text = text;
                        }
                    }
                    EventKind::AgentInputWithdrawn { id, message_id } => {
                        if let Some(u) = out.get_mut(&id) {
                            u.waiting.retain(|(m, _)| *m != message_id);
                        }
                    }
                    EventKind::AgentTurnStarted { id, message_id } => {
                        let u = out.entry(id).or_default();
                        u.waiting.retain(|(m, _)| *m != message_id);
                        u.running = Some(message_id);
                    }
                    EventKind::AgentTurnCompleted { id, message_id, .. } => {
                        if let Some(u) = out.get_mut(&id)
                            && u.running == Some(message_id)
                        {
                            u.running = None;
                        }
                    }
                    EventKind::AgentRemoved { id, .. } => {
                        out.remove(&id);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Takes over the agent's process left running by the previous hub; `false` when there
    /// is none to take over.
    async fn adopt(&self, agent: &Agent, running: Option<MessageId>) -> Result<bool, CoreError> {
        let Ok(resolved) = self.resolve_driver(agent).await else {
            return Ok(false);
        };
        let Some(session_id) = self.store().last_session_id(agent.id).await? else {
            return Ok(false);
        };
        // The same environment as at its start: it names the process to take over.
        let env = match &self.inner.setup {
            Some(setup) => setup.environment(agent).await?,
            None => Vec::new(),
        };
        let (permission, permissions) = match &self.inner.setup {
            Some(setup) => setup.permissions(agent).await,
            None => (None, None),
        };
        let (account, context_windows) = match &self.inner.setup {
            Some(setup) => setup.context_windows(agent).await,
            None => (None, HashMap::new()),
        };
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let generation = self.inner.generation.fetch_add(1, Ordering::Relaxed);
        let spec = SessionSpec {
            agent: agent.clone(),
            mcp_servers: Vec::new(),
            permission: permission.unwrap_or_else(|| permission_of(agent)),
            permissions,
            command: command_of(agent),
            instructions: None,
            env,
            events: events_tx,
            context_windows,
        };
        let Some(session) = resolved
            .driver
            .adopt(&session_id, running.is_some(), spec)
            .await?
        else {
            return Ok(false);
        };
        let diff_dir = (!is_remote_agent(agent) && !resolved.driver.capabilities().structured_diff)
            .then(|| agent.cwd.clone());
        self.install(
            agent.id,
            Arc::from(session),
            Channels {
                account,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
            },
            diff_dir,
            running,
            resolved.driver.capabilities().steer,
        )
        .await;
        let status = if running.is_some() {
            AgentStatus::Running
        } else {
            AgentStatus::Idle
        };
        set_status(&self.inner.bus, agent.id, status).await;
        publish(
            &self.inner.bus,
            EventKind::AgentAdopted {
                id: agent.id,
                message_id: running,
            },
        )
        .await;
        Ok(true)
    }

    /// Puts messages delivered before the hub restarted back in the agent's line (they
    /// were announced then; they are not announced again).
    async fn requeue(
        &self,
        id: AgentId,
        waiting: Vec<(MessageId, Prompt)>,
    ) -> Result<(), CoreError> {
        let agent = self.start(&AgentKey::Id(id)).await?;
        let live = self
            .inner
            .live
            .lock()
            .await
            .get(&agent.id)
            .cloned()
            .filter(|l| !l.inbox.is_closed())
            .ok_or_else(|| CoreError::Agent(format!("agent {} stopped", agent.name)))?;
        for message in waiting {
            live.inbox.push(message, false);
        }
        self.announce_delivery(agent.id).await;
        Ok(())
    }

    /// The hub is going away: agents running in runtime hosts are left running for the
    /// next hub to take over (their waiting messages with them); the others are stopped.
    pub async fn leave(&self) {
        crossagents_drivers::host::leave();
        let lives: Vec<(AgentId, Arc<Live>)> = self.inner.live.lock().await.drain().collect();
        for (id, live) in lives {
            if live.session.outlives_hub() {
                let _ = live.control.send(Control::Detached);
                continue;
            }
            self.withdraw_waiting(id, &live).await;
            let _ = live.session.interrupt().await;
            live.session.shutdown().await;
            let _ = live.control.send(Control::Stopped);
            set_status(&self.inner.bus, id, AgentStatus::Stopped).await;
        }
    }

    /// Takes back every message still waiting in a session that goes away.
    async fn withdraw_waiting(&self, id: AgentId, live: &Live) {
        self.withdraw_queue(id, &live.inbox).await;
    }

    /// Takes back what waits in `queue`, the way [`Self::withdraw_waiting`] does.
    async fn withdraw_queue(&self, id: AgentId, queue: &Inbox) {
        let waiting: Vec<MessageId> = queue
            .waiting
            .lock()
            .unwrap()
            .drain(..)
            .map(|(m, _)| m)
            .collect();
        for message_id in waiting {
            if let Err(err) = self.store().settle_carried_notices(message_id, false).await {
                tracing::warn!(%message_id, error = %err, "cannot release notices a waiting message carried");
            }
            self.inner.notice_state.clear_digest_if(id, message_id);
            publish(
                &self.inner.bus,
                EventKind::AgentInputWithdrawn { id, message_id },
            )
            .await;
        }
    }

    /// Takes back the queue carried to a renewed or starting session that never opened: a stopped,
    /// archived or deleted agent does not get its messages through a session it lost.
    async fn withdraw_carried(&self, id: AgentId) {
        let Some(queue) = self.inner.carried.lock().await.get(&id).cloned() else {
            return;
        };
        let _admission = queue.admit.lock().await;
        self.inner.carried.lock().await.remove(&id);
        queue.close();
        self.withdraw_queue(id, &queue).await;
    }

    /// Whether messages wait in the queue carried to a renewed or starting session that has not opened.
    pub(super) async fn carried_waiting(&self, id: AgentId) -> bool {
        self.inner
            .carried
            .lock()
            .await
            .get(&id)
            .is_some_and(|queue| queue.has_waiting())
    }

    fn clear_starting_token(&self, id: AgentId, token: u64) {
        let mut starting = self.inner.starting.lock().unwrap();
        if starting.get(&id) == Some(&token) {
            starting.remove(&id);
        }
    }

    /// Starts the agent's session if it is not running. Idempotent.
    pub async fn start(&self, key: &AgentKey) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(key).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        if self.is_live(agent.id).await {
            return Ok(agent);
        }
        // Read again under the lock: `place` may have moved it meanwhile.
        let agent = self.store().get_agent(&AgentKey::Id(agent.id)).await?;
        self.open(&agent, false).await?;
        Ok(agent)
    }

    /// Starts a session in the background for messages already queued in [`RuntimeInner::carried`].
    pub(super) async fn ensure_started(&self, id: AgentId, token: u64) {
        let _starting = StartingGuard {
            inner: Arc::clone(&self.inner),
            id,
            token,
        };
        let lock = self.agent_lock(id).await;
        let _guard = lock.lock().await;
        if self.is_live(id).await {
            self.clear_starting_token(id, token);
            return;
        }
        if !self.inner.carried.lock().await.contains_key(&id) {
            self.clear_starting_token(id, token);
            return;
        }
        let agent = match self.store().get_agent(&AgentKey::Id(id)).await {
            Ok(agent) => agent,
            Err(err) => {
                self.fail_pending_startup(id, token, &err).await;
                return;
            }
        };
        if agent.archived_at.is_some() {
            self.withdraw_carried(id).await;
            self.clear_starting_token(id, token);
            return;
        }
        if let Err(err) = self.open(&agent, false).await {
            self.fail_pending_startup(id, token, &err).await;
        }
    }

    /// Releases pending queued messages and updates status when background startup fails.
    async fn fail_pending_startup(&self, id: AgentId, token: u64, err: &CoreError) {
        let pending = self.inner.carried.lock().await.get(&id).cloned();
        if let Some(inbox) = pending {
            let _admission = inbox.admit.lock().await;
            self.inner.carried.lock().await.remove(&id);
            self.clear_starting_token(id, token);
            inbox.close();
            self.withdraw_queue(id, &inbox).await;
        } else {
            self.clear_starting_token(id, token);
        }
        self.inner.clients.lock().await.forget(id);
        if let Ok(agent) = self.store().get_agent(&AgentKey::Id(id)).await
            && agent.status != AgentStatus::Error
        {
            publish(
                &self.inner.bus,
                EventKind::AgentError {
                    id,
                    message: err.to_string(),
                },
            )
            .await;
            set_status(&self.inner.bus, id, AgentStatus::Error).await;
        }
        self.announce_delivery(id).await;
    }

    /// Opens (or resumes) the agent's session; the caller holds its lock. With `carry` a
    /// session that cannot be resumed is an error instead of a new one: the agent was moved
    /// to work with its conversation.
    async fn open(&self, agent: &Agent, carry: bool) -> Result<(), CoreError> {
        let agent = agent.clone();
        let resolved = match self.resolve_driver(&agent).await {
            Ok(resolved) => resolved,
            Err(err) => {
                let err = match err {
                    CoreError::NotFound { .. } => {
                        CoreError::Agent(format!("unknown plugin {:?}", agent.plugin))
                    }
                    other => other,
                };
                publish(
                    &self.inner.bus,
                    EventKind::AgentError {
                        id: agent.id,
                        message: err.to_string(),
                    },
                )
                .await;
                set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                self.announce_delivery(agent.id).await;
                return Err(err);
            }
        };

        set_status(&self.inner.bus, agent.id, AgentStatus::Starting).await;
        if let Some(message) = resolved.warning {
            publish(
                &self.inner.bus,
                EventKind::AgentError {
                    id: agent.id,
                    message,
                },
            )
            .await;
        }
        let extras = match &self.inner.setup {
            Some(setup) => match setup.prepare(&agent).await {
                Ok(extras) => extras,
                Err(err) => {
                    publish(
                        &self.inner.bus,
                        EventKind::AgentError {
                            id: agent.id,
                            message: err.to_string(),
                        },
                    )
                    .await;
                    set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                    self.announce_delivery(agent.id).await;
                    return Err(err);
                }
            },
            None => SessionExtras::default(),
        };
        let (account, context_windows) = match &self.inner.setup {
            Some(setup) => setup.context_windows(&agent).await,
            None => (None, HashMap::new()),
        };
        let (mut events_tx, mut events_rx) = mpsc::unbounded_channel();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let generation = self.inner.generation.fetch_add(1, Ordering::Relaxed);

        let spec = |events: &mpsc::UnboundedSender<SessionEvent>| SessionSpec {
            agent: agent.clone(),
            mcp_servers: extras.mcp_servers.clone(),
            permission: extras.permission.unwrap_or_else(|| permission_of(&agent)),
            permissions: extras.permissions.clone(),
            command: command_of(&agent),
            instructions: extras.instructions.clone(),
            env: extras.env.clone(),
            events: events.clone(),
            context_windows: context_windows.clone(),
        };
        // Carry on the agent's last conversation when the driver can, unless it is known
        // not to carry on from where the agent is now.
        let lost = agent.context_lost().map(str::to_owned);
        // A renewed session (a new round's lead) starts fresh without a warning: it is the
        // normal way a round starts, and the handoff in its kickoff carries the facts.
        let renewed = agent.config.get(NEW_SESSION).is_some();
        // A segment's session rejoined by id (`begin_segment`), or the teammate's own
        // conversation put back when a segment ended: that one, not the last it started.
        let pinned = agent
            .config
            .get(RESUME_SESSION)
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let previous = if resolved.driver.capabilities().resume && lost.is_none() && !renewed {
            match pinned.clone() {
                Some(id) => Some(id),
                None => self
                    .store()
                    .last_session_id(agent.id)
                    .await
                    .unwrap_or_default(),
            }
        } else {
            None
        };
        let opened = match previous {
            Some(previous) => match tokio::time::timeout(
                OPEN_TIMEOUT,
                resolved.driver.resume(&previous, spec(&events_tx)),
            )
            .await
            .unwrap_or_else(|_| Err(CoreError::Agent("启动会话超时（超过 90 秒）".into())))
            {
                Ok(session) => Ok(session),
                Err(err) if carry => Err(CoreError::Agent(format!(
                    "cannot resume {}'s session in {} ({err}): its context was not carried over",
                    agent.name,
                    agent.cwd.display()
                ))),
                Err(err) => {
                    publish(
                        &self.inner.bus,
                        EventKind::AgentWarning {
                            id: agent.id,
                            message: format!(
                                "cannot resume the previous session ({err}); started a new one"
                            ),
                        },
                    )
                    .await;
                    // A channel of its own: what the failed attempt still reports (its
                    // process exiting) must not end the new session.
                    (events_tx, events_rx) = mpsc::unbounded_channel();
                    tokio::time::timeout(OPEN_TIMEOUT, resolved.driver.open(spec(&events_tx)))
                        .await
                        .unwrap_or_else(|_| {
                            Err(CoreError::Agent("启动会话超时（超过 90 秒）".into()))
                        })
                }
            },
            None => tokio::time::timeout(OPEN_TIMEOUT, resolved.driver.open(spec(&events_tx)))
                .await
                .unwrap_or_else(|_| Err(CoreError::Agent("启动会话超时（超过 90 秒）".into()))),
        };
        drop(events_tx);
        let session: Arc<dyn DriverSession> = match opened {
            Ok(session) => Arc::from(session),
            Err(err) => {
                publish(
                    &self.inner.bus,
                    EventKind::AgentError {
                        id: agent.id,
                        message: err.to_string(),
                    },
                )
                .await;
                set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                self.announce_delivery(agent.id).await;
                return Err(err);
            }
        };

        // Only now that the new session is up: a start that failed says it again next time.
        // Both marks are cleared once the new session is up. A renewed session (a round the lead
        // chose to start) is not a loss of context: its handoff is in the kickoff, so no warning.
        if renewed {
            self.forget_mark(agent.id, NEW_SESSION).await;
        }
        if pinned.is_some() {
            self.forget_mark(agent.id, RESUME_SESSION).await;
        }
        if let Some(why) = lost {
            self.forget_lost_context(agent.id).await;
            if !renewed {
                publish(
                    &self.inner.bus,
                    EventKind::AgentWarning {
                        id: agent.id,
                        message: format!("这是新会话，没有带上之前的上下文：{why}"),
                    },
                )
                .await;
            }
        }

        // Drivers that do not report what a turn changed get it worked out by the hub.
        let diff_dir = (!is_remote_agent(&agent)
            && !resolved.driver.capabilities().structured_diff)
            .then(|| agent.cwd.clone());
        self.install(
            agent.id,
            session,
            Channels {
                account,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
            },
            diff_dir,
            None,
            resolved.driver.capabilities().steer,
        )
        .await;
        Ok(())
    }

    /// Stops an idle live session before moving the agent, or fails with `Busy` if a turn or
    /// queued message is waiting. Caller holds `agent_lock(agent.id)`.
    async fn stop_idle_for_move(&self, agent: &Agent) -> Result<(), CoreError> {
        if self.carried_waiting(agent.id).await {
            return Err(CoreError::Busy(format!(
                "messages are waiting for {}",
                agent.name
            )));
        }
        let live = {
            let mut live = self.inner.live.lock().await;
            match live.get(&agent.id) {
                Some(l) => match l.inbox.busy_with(&agent.name) {
                    Some(why) => return Err(CoreError::Busy(why)),
                    None => live.remove(&agent.id),
                },
                None => None,
            }
        };
        if let Some(live) = live {
            live.session.shutdown().await;
            let _ = live.control.send(Control::Stopped);
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        }
        self.inner.going_home.lock().await.remove(&agent.id);
        Ok(())
    }

    /// Moves the agent to work in `dir`: an idle session's process
    /// stops, and the session resumes there, with its conversation. Busy while a turn runs
    /// or a message waits: what was asked of it is not cut off, nor put behind the move.
    /// With `carry` the session resumes right away and failing to is an error (it is not
    /// replaced by a new one); without, it resumes with its next message, as any start does.
    pub async fn place(&self, key: &AgentKey, dir: &Path, carry: bool) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(key).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        self.stop_idle_for_move(&agent).await?;
        if agent.cwd != dir {
            self.store().update_agent_cwd(agent.id, dir).await?;
        }
        // Back in its workspace after a segment: its own conversation, model and account
        // are put back with it.
        if dir == agent.home() {
            self.end_segment(&agent).await?;
        }
        let agent = self.store().get_agent(&AgentKey::Id(agent.id)).await?;
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        if carry && self.store().last_session_id(agent.id).await?.is_some() {
            self.open(&agent, true).await?;
        }
        Ok(agent)
    }

    /// Moves the teammate into `dir` for a segment of its life (a task): `plan` says which
    /// CLI session it works in and what it runs on, and what it goes back to is kept in its
    /// config until [`Self::place`] sends it home. Busy while a turn runs or a message waits,
    /// as `place` is. A new session opens with its first message; one that is resumed (its
    /// own conversation, or the task's session rejoined) opens now, and failing to is an
    /// error, never a new session. Begun again while in a segment (a rejoin), it keeps what
    /// the first one recorded to go back to.
    pub async fn begin_segment(
        &self,
        key: &AgentKey,
        dir: &Path,
        plan: &SegmentPlan,
    ) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(key).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        self.stop_idle_for_move(&agent).await?;
        // Read again after the live session went: it may have written the record meanwhile.
        let mut record = self.store().get_agent(&AgentKey::Id(agent.id)).await?;
        if !record.config.is_object() {
            record.config = serde_json::json!({});
        }
        let own_session = !matches!(plan.session, SegmentSession::Keep);
        let last = self.store().last_session_id(agent.id).await?;
        let config = record.config.as_object_mut().expect("config is an object");
        // What it goes back to: noted once, when the segment first changes something, and
        // added to when a later part of the same segment (a rejoin, another account) does.
        let mut home = config
            .get(SEGMENT_HOME)
            .and_then(|v| serde_json::from_value::<SegmentHome>(v.clone()).ok());
        if home.is_none() && own_session {
            home = Some(SegmentHome {
                own_session: true,
                // A next session that was marked to start clean stays clean at the end.
                session: if config.contains_key(NEW_SESSION) {
                    None
                } else {
                    config
                        .get(RESUME_SESSION)
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                        .or(last)
                },
                ..SegmentHome::default()
            });
        }
        if plan.overrides_setup() && home.is_none() {
            home = Some(SegmentHome::default());
        }
        if let Some(home) = home.as_mut() {
            if plan.model.is_some() && !home.model_set {
                home.model_set = true;
                home.model = record.model.clone();
            }
            if plan.effort.is_some() && !home.effort_set {
                home.effort_set = true;
                home.effort = config
                    .get("effort")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
            if plan.account.is_some() && !home.account_set {
                home.account_set = true;
                home.account = config
                    .get("account")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
            config.insert(
                SEGMENT_HOME.into(),
                serde_json::to_value(&*home).expect("a plain struct"),
            );
        }
        match &plan.session {
            SegmentSession::New => {
                config.remove(RESUME_SESSION);
                config.insert(NEW_SESSION.into(), serde_json::json!(true));
            }
            SegmentSession::Resume(id) => {
                config.remove(NEW_SESSION);
                config.insert(RESUME_SESSION.into(), serde_json::json!(id));
            }
            SegmentSession::Keep => {}
        }
        if let Some(effort) = &plan.effort {
            config.insert("effort".into(), effort.clone().into());
        }
        if let Some(account) = &plan.account {
            config.insert("account".into(), account.clone().into());
        }
        if plan.model.is_some() {
            self.store()
                .update_agent_model(agent.id, plan.model.as_deref())
                .await?;
        }
        self.store()
            .update_agent_config(agent.id, &record.config)
            .await?;
        if agent.cwd != dir {
            self.store().update_agent_cwd(agent.id, dir).await?;
        }
        let agent = self.store().get_agent(&AgentKey::Id(agent.id)).await?;
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        let resumes = match &plan.session {
            SegmentSession::New => false,
            SegmentSession::Resume(_) => true,
            SegmentSession::Keep => self.store().last_session_id(agent.id).await?.is_some(),
        };
        if resumes {
            self.open(&agent, true).await?;
        }
        Ok(agent)
    }

    /// The segment of `agent` ended and it is back in its workspace: its own conversation,
    /// model, effort and account come back, and the next session it opens is its own, not
    /// the segment's. Does nothing for an agent that is in no segment.
    async fn end_segment(&self, agent: &Agent) -> Result<(), CoreError> {
        let Some(home) = agent
            .config
            .get(SEGMENT_HOME)
            .and_then(|v| serde_json::from_value::<SegmentHome>(v.clone()).ok())
        else {
            return Ok(());
        };
        let mut config = agent.config.clone();
        if let Some(map) = config.as_object_mut() {
            map.remove(SEGMENT_HOME);
            if home.own_session {
                match &home.session {
                    Some(id) => {
                        map.remove(NEW_SESSION);
                        map.insert(RESUME_SESSION.into(), serde_json::json!(id));
                    }
                    None => {
                        map.remove(RESUME_SESSION);
                        map.insert(NEW_SESSION.into(), serde_json::json!(true));
                    }
                }
            }
            for (set, key, value) in [
                (home.effort_set, "effort", &home.effort),
                (home.account_set, "account", &home.account),
            ] {
                if !set {
                    continue;
                }
                match value {
                    Some(v) => {
                        map.insert(key.into(), v.clone().into());
                    }
                    None => {
                        map.remove(key);
                    }
                }
            }
        }
        if home.model_set && home.model != agent.model {
            self.store()
                .update_agent_model(agent.id, home.model.as_deref())
                .await?;
        }
        self.store().update_agent_config(agent.id, &config).await
    }

    /// Stops the agent's session. Stopping a stopped agent is fine.
    pub async fn stop(&self, key: &AgentKey) -> Result<(), CoreError> {
        let agent = self.store().get_agent(key).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        // Nothing can repeat a send to a session that is gone.
        self.inner.clients.lock().await.forget(agent.id);
        // A renewed or starting session that never opened goes with it, its waiting messages withdrawn.
        self.withdraw_carried(agent.id).await;
        let Some(live) = self.inner.live.lock().await.remove(&agent.id) else {
            // Even without a live session, clear any stale Starting/queued indicator on clients.
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
            self.announce_delivery(agent.id).await;
            return Ok(());
        };
        self.withdraw_waiting(agent.id, &live).await;
        let _ = live.session.interrupt().await;
        live.session.shutdown().await;
        let _ = live.control.send(Control::Stopped);
        set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        self.announce_delivery(agent.id).await;
        Ok(())
    }

    /// Ends the agent's session so that its next message opens a new one: how a new round's
    /// lead starts. The conversation stays in the transcript and the event log, under the old
    /// session id. Busy only while a turn runs: messages waiting in the queue are not left
    /// behind, the queue moves to the new session ([`RuntimeInner::carried`]), ahead of what is sent
    /// after this call. `false` for an agent that runs outside the hub.
    pub async fn renew(&self, key: &AgentKey) -> Result<bool, CoreError> {
        let agent = self.store().get_agent(key).await?;
        // An archived one gets no mark: its next open would start fresh without a handoff,
        // dropping its context on restore.
        if agent.archived_at.is_some() {
            return Ok(false);
        }
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        let live = self.inner.live.lock().await.get(&agent.id).cloned();
        if let Some(live) = &live {
            // Decided under the queue's lock, before any await: a turn that just began keeps
            // its session, and a turn that just ended cannot take the next message any more.
            if !live.inbox.close_if_idle() {
                return Err(CoreError::Busy(format!(
                    "{} is in the middle of a turn",
                    agent.name
                )));
            }
            // What waits is carried before anything else is written, so that a failing mark
            // below cannot lose it. Nothing is withdrawn: nothing is lost.
            let mut carried = self.inner.carried.lock().await;
            match carried.get(&agent.id) {
                Some(queue) => queue.take_from(&live.inbox),
                None => {
                    carried.insert(agent.id, live.inbox.clone());
                }
            }
        }
        // Written before the old session ends: whatever opens the session next starts it fresh.
        let marked = self.mark_new_session(agent.id).await;
        if let Some(live) = live {
            self.inner.live.lock().await.remove(&agent.id);
            let _ = live.session.interrupt().await;
            live.session.shutdown().await;
            let _ = live.control.send(Control::Stopped);
        }
        set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        self.announce_delivery(agent.id).await;
        marked?;
        Ok(true)
    }

    /// Records that the agent's next session starts fresh ([`NEW_SESSION`]); the open drops
    /// the mark once it has started.
    async fn mark_new_session(&self, id: AgentId) -> Result<(), CoreError> {
        let mut record = self.store().get_agent(&AgentKey::Id(id)).await?;
        if !record.config.is_object() {
            record.config = serde_json::json!({});
        }
        if let Some(config) = record.config.as_object_mut() {
            config.insert(NEW_SESSION.into(), serde_json::json!(true));
        }
        self.store().update_agent_config(id, &record.config).await
    }

    /// Stops every session; used when the hub shuts down.
    pub async fn stop_all(&self) {
        let ids: Vec<AgentId> = self.inner.live.lock().await.keys().copied().collect();
        for id in ids {
            if let Err(err) = self.stop(&AgentKey::Id(id)).await {
                tracing::warn!(%id, error = %err, "cannot stop agent");
            }
        }
    }
}
