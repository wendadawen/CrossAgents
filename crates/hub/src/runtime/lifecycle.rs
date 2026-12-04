use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use crossagents_core::driver::WorkerSessionPermission;
use crossagents_core::{
    Agent, AgentId, AgentStatus, AttachmentSupport, CoreError, DriverSession, EventKind,
    McpServerSpec, MessageId, PermissionPolicy,
};
use tokio::sync::mpsc;

use super::controls::permission_of;
use super::inbox::Inbox;
use super::{Control, NEW_SESSION, Runtime, publish, set_status};

mod open;

/// Extra per-session setup supplied by higher layers (collaboration MCP server, role
/// instructions, ...).
#[async_trait]
pub(crate) trait SessionSetup: Send + Sync {
    async fn prepare(&self, agent: &Agent) -> Result<SessionExtras, CoreError>;

    async fn revoke_credential(&self, _token: &str) {}
    async fn bind_mcp_session(&self, _token: &str, _binding: super::McpSessionBinding) {}
    async fn revoke_agent_credentials(&self, _agent: AgentId) {}
    async fn adoption_credential(&self, _agent: &Agent) -> Result<Option<String>, CoreError> {
        Ok(None)
    }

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
pub(crate) struct SessionExtras {
    pub mcp_servers: Vec<McpServerSpec>,
    pub credential: Option<String>,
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
    pub(super) credential: Option<String>,
    pub(super) session: Arc<dyn DriverSession>,
    pub(super) permissions: Option<Arc<dyn crossagents_core::PermissionHandler>>,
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

struct StartingGuard {
    inner: Arc<super::RuntimeInner>,
    id: AgentId,
    token: u64,
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        let mut starting = crate::lock_unpoisoned(&self.inner.starting);
        if starting.get(&self.id) == Some(&self.token) {
            starting.remove(&self.id);
        }
    }
}

impl Runtime {
    pub(super) async fn revoke_credential(&self, token: Option<&str>) {
        if let (Some(setup), Some(token)) = (&self.inner.setup, token) {
            setup.revoke_credential(token).await;
        }
    }

    /// Takes back every message still waiting in a session that goes away.
    pub(super) async fn withdraw_waiting(&self, id: AgentId, live: &Live) {
        self.withdraw_queue(id, &live.inbox).await;
    }

    /// Takes back what waits in `queue`, the way [`Self::withdraw_waiting`] does.
    async fn withdraw_queue(&self, id: AgentId, queue: &Inbox) {
        let waiting: Vec<MessageId> = crate::lock_unpoisoned(&queue.waiting)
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
        let mut starting = crate::lock_unpoisoned(&self.inner.starting);
        if starting.get(&id) == Some(&token) {
            starting.remove(&id);
        }
    }

    async fn is_worker(&self, id: AgentId) -> Result<bool, CoreError> {
        let Some(work_id) = self.store().team_work(id).await? else {
            return Ok(false);
        };
        let work = self.store().get_work(work_id).await?;
        Ok(work.lead != id
            && (work.team.contains(&id)
                || self
                    .store()
                    .claim_of(id)
                    .await?
                    .is_some_and(|c| c.role != crossagents_core::ClaimRole::Lead)))
    }

    pub(super) async fn worker_permission(
        &self,
        agent: &Agent,
        effective: PermissionPolicy,
    ) -> Result<Option<WorkerSessionPermission>, CoreError> {
        Ok(self
            .is_worker(agent.id)
            .await?
            .then_some(WorkerSessionPermission {
                configured: PermissionPolicy::configured(agent),
                effective,
            }))
    }

    async fn record_worker_permission(
        &self,
        id: AgentId,
        permission: Option<WorkerSessionPermission>,
    ) -> Result<(), CoreError> {
        match permission {
            Some(permission) => {
                self.store()
                    .set_worker_session_permission(id, Some(permission))
                    .await
            }
            None => Ok(()),
        }
    }

    /// At a turn boundary, retire a worker's old process if the
    /// shared choice changed. The conversation and every queued message are carried to
    /// the next driver session. The running turn, if any, keeps its original permission.
    pub(super) fn refresh_team_permission(
        &self,
        id: AgentId,
        generation: u64,
        launched: Option<WorkerSessionPermission>,
    ) -> futures::future::BoxFuture<'_, Result<bool, CoreError>> {
        Box::pin(async move {
            let lock = self.agent_lock(id).await;
            let _guard = lock.lock().await;
            let Some(live) = self.inner.live.lock().await.get(&id).cloned() else {
                return Ok(true);
            };
            if generation != live.generation {
                return Ok(true);
            }
            let current = if self.is_worker(id).await? {
                let agent = self.store().get_agent(id).await?;
                let effective = match &self.inner.setup {
                    Some(setup) => setup
                        .permissions(&agent)
                        .await
                        .0
                        .unwrap_or_else(|| permission_of(&agent)),
                    None => permission_of(&agent),
                };
                Some(WorkerSessionPermission {
                    configured: PermissionPolicy::configured(&agent),
                    effective,
                })
            } else {
                None
            };
            if current == launched {
                return Ok(false);
            }
            // A sender holding admission may still be putting a message in the old inbox.
            let admission = live.inbox.admit.lock().await;
            if !live.inbox.close_if_idle() {
                return Ok(false);
            }
            {
                let mut active = self.inner.live.lock().await;
                let mut carried = self.inner.carried.lock().await;
                // A different inbox: the old Live's Drop closes its own queue.
                carried
                    .entry(id)
                    .or_insert_with(|| Arc::new(Inbox::default()))
                    .take_from(&live.inbox);
                active.remove(&id);
            }
            drop(admission);
            self.revoke_credential(live.credential.as_deref()).await;
            if let Some(handler) = &live.permissions {
                handler
                    .cancel_approvals(
                        crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded,
                    )
                    .await;
            }
            live.session.shutdown().await;
            let _ = live.control.send(Control::Stopped);
            set_status(&self.inner.bus, id, AgentStatus::Stopped).await;
            if self.carried_waiting(id).await {
                // The new session uses the permission from its own freshly loaded snapshot.
                let agent = self.store().get_agent(id).await?;
                if let Err(err) = self.open(&agent, false).await {
                    self.withdraw_carried(id).await;
                    return Err(err);
                }
            }
            self.announce_delivery(id).await;
            Ok(true)
        })
    }

    /// Starts the agent's session if it is not running. Idempotent.
    pub(crate) async fn start(&self, id: AgentId) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(id).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        if self.is_live(agent.id).await {
            return Ok(agent);
        }
        // Read again under the lock: `place` may have moved it meanwhile.
        let agent = self.store().get_agent(agent.id).await?;
        self.open(&agent, false).await?;
        Ok(agent)
    }

    /// Schedules startup for messages already queued in `RuntimeInner::carried`.
    /// Keep this boundary synchronous: the new session can deliver more messages from
    /// its event pump, and exposing its future to delivery would make Send inference cyclic.
    pub(super) fn spawn_pending_start(&self, id: AgentId, token: u64) {
        let runtime = self.clone_handle();
        tokio::spawn(async move {
            runtime.ensure_started(id, token).await;
        });
    }

    async fn ensure_started(&self, id: AgentId, token: u64) {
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
        let agent = match self.store().get_agent(id).await {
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
        if let Ok(agent) = self.store().get_agent(id).await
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

    /// Stops the agent's session. Stopping a stopped agent is fine.
    pub(crate) async fn stop(&self, id: AgentId) -> Result<(), CoreError> {
        let agent = self.store().get_agent(id).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        // Nothing can repeat a send to a session that is gone.
        self.inner.clients.lock().await.forget(agent.id);
        // A renewed or starting session that never opened goes with it, its waiting messages withdrawn.
        self.withdraw_carried(agent.id).await;
        if let Some(setup) = &self.inner.setup {
            setup.revoke_agent_credentials(agent.id).await;
        }
        let Some(live) = self.inner.live.lock().await.remove(&agent.id) else {
            // Even without a live session, clear any stale Starting/queued indicator on clients.
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
            self.announce_delivery(agent.id).await;
            return Ok(());
        };
        self.revoke_credential(live.credential.as_deref()).await;
        self.withdraw_waiting(agent.id, &live).await;
        if let Some(handler) = &live.permissions {
            handler
                .cancel_approvals(
                    crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded,
                )
                .await;
        }
        let _ = live.session.interrupt().await;
        live.session.shutdown().await;
        let _ = live.control.send(Control::Stopped);
        set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        self.announce_delivery(agent.id).await;
        Ok(())
    }
}

#[async_trait::async_trait]
impl crate::accounts::AgentStopper for Runtime {
    async fn stop_agent(&self, id: AgentId) -> Result<(), CoreError> {
        self.stop(id).await
    }
}

impl Runtime {
    /// Ends the agent's session so that its next message opens a new one: how a new round's
    /// lead starts. The conversation stays in the transcript and the event log, under the old
    /// session id. Busy only while a turn runs: messages waiting in the queue are not left
    /// behind, the queue moves to the new session ([`RuntimeInner::carried`]), ahead of what is sent
    /// after this call. `false` for an agent that runs outside the hub.
    pub(crate) async fn renew(&self, id: AgentId) -> Result<bool, CoreError> {
        let agent = self.store().get_agent(id).await?;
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
            self.revoke_credential(live.credential.as_deref()).await;
            let _ = live.session.interrupt().await;
            if let Some(handler) = &live.permissions {
                handler
                    .cancel_approvals(
                        crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded,
                    )
                    .await;
            }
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
        let mut record = self.store().get_agent(id).await?;
        if !record.config.is_object() {
            record.config = serde_json::json!({});
        }
        if let Some(config) = record.config.as_object_mut() {
            config.insert(NEW_SESSION.into(), serde_json::json!(true));
        }
        self.store().update_agent_config(id, &record.config).await
    }

    /// Stops every session; used when the hub shuts down.
    pub(crate) async fn stop_all(&self) {
        let ids: Vec<AgentId> = self.inner.live.lock().await.keys().copied().collect();
        for id in ids {
            if let Err(err) = self.stop(id).await {
                tracing::warn!(%id, error = %err, "cannot stop agent");
            }
        }
    }
}
