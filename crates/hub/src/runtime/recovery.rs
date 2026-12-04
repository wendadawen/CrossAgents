use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, EventKind, MessageId, MessageSource, PendingNotice,
    Prompt, SessionSpec, StopReason,
};
use tokio::sync::mpsc;

use super::controls::{command_of, permission_of};
use super::lifecycle::Live;
use super::{Channels, Control, Recovery, Runtime, publish, set_status};

/// One agent's unfinished business in the event log.
#[derive(Debug, Default)]
struct Unfinished {
    /// The turn that started and did not end.
    running: Option<MessageId>,
    /// Messages delivered that never started, in order.
    waiting: Vec<Waiting>,
    /// Waiting members observed in a snapshot before a possible pop.
    announced: HashSet<MessageId>,
    seen_inputs: HashSet<MessageId>,
    /// Carrier receipts can precede the input acceptance, and survive row invalidation.
    notice_carriers: HashSet<MessageId>,
}

#[derive(Debug)]
struct Waiting {
    id: MessageId,
    prompt: Prompt,
    from: Option<MessageSource>,
    digest: bool,
    carried: Vec<PendingNotice>,
}

impl Runtime {
    /// Picks up where the previous hub left off, at hub start before anything else runs: takes over the agent processes it left running in
    /// runtime hosts, closes the turns lost with it as `interrupted`, queues again the
    /// messages that never started, and marks every other agent stopped. `since`: the
    /// event seq to look back from (`None`: nothing to pick up but processes).
    pub(crate) async fn recover(
        self: &Arc<Self>,
        since: Option<u64>,
    ) -> Result<Recovery, CoreError> {
        let discovery = crossagents_drivers::host::discover().await;
        let mut unfinished = match since {
            Some(since) => self.unfinished(since).await?,
            None => HashMap::new(),
        };
        // Pending rows also identify a digest written before the durable carrier receipt.
        // A person's queued message keeps its own rows and original prompt across recovery.
        let mut carriers: HashMap<MessageId, Vec<PendingNotice>> = HashMap::new();
        for row in self.store().list_pending_notices(None).await? {
            if let Some(message) = row.carried_by {
                carriers.entry(message).or_default().push(row);
            }
        }
        for (id, work) in &mut unfinished {
            let withdrawn: Vec<_> = work
                .waiting
                .iter()
                .filter(|waiting| {
                    waiting.from == Some(MessageSource::Notice)
                        && (waiting.digest || carriers.contains_key(&waiting.id))
                })
                .map(|waiting| waiting.id)
                .collect();
            work.waiting
                .retain(|waiting| !withdrawn.contains(&waiting.id));
            for message_id in withdrawn {
                publish(
                    &self.inner.bus,
                    EventKind::AgentInputWithdrawn {
                        id: *id,
                        message_id,
                    },
                )
                .await;
            }
            for waiting in &mut work.waiting {
                if waiting.from.as_ref().is_none_or(MessageSource::is_person) {
                    waiting.carried = carriers.remove(&waiting.id).unwrap_or_default();
                }
            }
        }
        // An unstarted digest is rebuilt by the notice clock from valid rows. A running
        // turn or queued person keeps ownership until its own claim or settlement.
        let keep: Vec<MessageId> = unfinished
            .values()
            .flat_map(|work| {
                work.running.into_iter().chain(
                    work.waiting
                        .iter()
                        .filter(|waiting| !waiting.carried.is_empty())
                        .map(|waiting| waiting.id),
                )
            })
            .collect();
        if let Err(err) = self.store().release_stranded_notices(&keep).await {
            tracing::warn!(error = %err, "cannot release notices the previous hub left");
            for message in carriers.keys().filter(|message| !keep.contains(message)) {
                self.release_notice_carrier(*message).await;
            }
        }
        let mut recovery = Recovery::default();
        for agent in self.store().list_agents().await? {
            let running = unfinished.get(&agent.id).and_then(|u| u.running);
            let was_live = matches!(
                agent.status,
                AgentStatus::Idle | AgentStatus::Running | AgentStatus::Starting
            );
            let adopt = was_live && !discovery.live.is_empty() && agent.archived_at.is_none();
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
            if since.is_some() {
                super::tool_evidence::ToolEvidence::recover_lost(&self.inner.bus, agent.id).await?;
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
            let agent = match self.store().get_agent(id).await {
                Ok(agent) => Some(agent),
                Err(CoreError::NotFound { .. }) => None,
                Err(err) => return Err(err),
            };
            let Some(agent) = agent.filter(|agent| agent.archived_at.is_none()) else {
                let _gate = self.inner.notice_state.gate.lock().await;
                for waiting in work.waiting {
                    if !waiting.carried.is_empty() {
                        self.release_notice_carrier(waiting.id).await;
                    }
                    publish(
                        &self.inner.bus,
                        EventKind::AgentInputWithdrawn {
                            id,
                            message_id: waiting.id,
                        },
                    )
                    .await;
                }
                continue;
            };
            recovery.requeued += work.waiting.len();
            let this = self.clone();
            tokio::spawn(async move {
                let messages: Vec<_> = work.waiting.iter().map(|waiting| waiting.id).collect();
                if let Err(err) = this.requeue(id, work.waiting).await {
                    tracing::warn!(agent = %agent.name, error = %err, "cannot queue the agent's waiting messages again");
                    let _gate = this.inner.notice_state.gate.lock().await;
                    for message_id in messages {
                        this.release_notice_carrier(message_id).await;
                        publish(
                            &this.inner.bus,
                            EventKind::AgentInputWithdrawn { id, message_id },
                        )
                        .await;
                    }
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
                        let unfinished = out.entry(id).or_default();
                        if unfinished.seen_inputs.insert(message_id) {
                            let digest = unfinished.notice_carriers.remove(&message_id)
                                && from == Some(MessageSource::Notice);
                            unfinished.waiting.push(Waiting {
                                id: message_id,
                                prompt: Prompt { text, attachments },
                                from,
                                digest,
                                carried: Vec::new(),
                            });
                        }
                    }
                    EventKind::AgentDeliveryChanged {
                        id,
                        pending: Some(pending),
                        ..
                    } => {
                        if let Some(u) = out.get_mut(&id) {
                            // An unstarted message already taken from the previous
                            // snapshot was next; an input persisted before admission
                            // must instead wait behind the announced order.
                            let announced = &u.announced;
                            u.waiting.sort_by_key(|waiting| {
                                pending.iter().position(|id| *id == waiting.id).map_or_else(
                                    || {
                                        if announced.contains(&waiting.id) {
                                            0
                                        } else {
                                            pending.len() + 1
                                        }
                                    },
                                    |index| index + 1,
                                )
                            });
                            u.announced.extend(pending);
                        }
                    }
                    EventKind::AgentInputUpdated {
                        id,
                        message_id,
                        text,
                    } => {
                        if let Some(waiting) = out.get_mut(&id).and_then(|u| {
                            u.waiting
                                .iter_mut()
                                .find(|waiting| waiting.id == message_id)
                        }) {
                            waiting.prompt.text = text;
                        }
                    }
                    EventKind::NoticeCarried { id, message_id, .. } => {
                        let work = out.entry(id).or_default();
                        if let Some(waiting) = work.waiting.iter_mut().find(|w| w.id == message_id)
                        {
                            waiting.digest = waiting.from == Some(MessageSource::Notice);
                        } else if !work.seen_inputs.contains(&message_id) {
                            work.notice_carriers.insert(message_id);
                        }
                    }
                    EventKind::AgentInputWithdrawn { id, message_id } => {
                        if let Some(u) = out.get_mut(&id) {
                            u.waiting.retain(|waiting| waiting.id != message_id);
                        }
                    }
                    EventKind::AgentTurnStarted { id, message_id } => {
                        let u = out.entry(id).or_default();
                        u.waiting.retain(|waiting| waiting.id != message_id);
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
        let credential = match &self.inner.setup {
            Some(setup) => setup.adoption_credential(agent).await?,
            None => None,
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
        let effective = permission.unwrap_or_else(|| permission_of(agent));
        let worker_permission = self.worker_permission(agent, effective).await?;
        if worker_permission.is_some()
            && worker_permission != self.store().worker_session_permission(agent.id).await?
        {
            // A surviving process may have been launched before a policy change. It is
            // released and subsequently reopened; the new Hub must never assume its policy.
            return Ok(false);
        }
        let (account, context_windows) = match &self.inner.setup {
            Some(setup) => setup.context_windows(agent).await,
            None => (None, HashMap::new()),
        };
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let generation = self.inner.generation.fetch_add(1, Ordering::Relaxed);
        let tool_evidence = super::tool_evidence::ToolEvidence::open(
            &self.inner.bus,
            agent.id,
            super::tool_evidence::SessionOrigin::Adopted { running },
        )
        .await?;
        if let Some(setup) = &self.inner.setup && let Some(token) = &credential {
            setup.bind_mcp_session(token, super::McpSessionBinding::Adopted(tool_evidence.instance())).await;
        }
        if let Some(handler) = &permissions {
            handler.bind_approval_session(tool_evidence.instance());
        }
        let spec = SessionSpec {
            agent: agent.clone(),
            mcp_servers: Vec::new(),
            permission: effective,
            permissions: permissions.clone(),
            command: command_of(agent),
            instructions: None,
            env,
            events: events_tx,
            context_windows,
        };
        let session = match resolved
            .driver
            .adopt(&session_id, running.is_some(), spec)
            .await
        {
            Ok(Some(session)) => session,
            result => {
                if let Some(handler) = &permissions {
                    handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                }
                return result.map(|_| false);
            }
        };
        let diff_dir = (!resolved.driver.capabilities().structured_diff).then(|| agent.cwd.clone());
        self.install(
            agent.id,
            Arc::from(session),
            Channels {
                account,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
                credential,
                worker_permission,
                permissions,
                tool_evidence,
            },
            diff_dir,
            super::tool_evidence::SessionOrigin::Adopted { running },
            resolved.driver.capabilities().steer,
        )
        .await?;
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
    async fn requeue(&self, id: AgentId, waiting: Vec<Waiting>) -> Result<(), CoreError> {
        let agent = self.start(id).await?;
        let live = self
            .inner
            .live
            .lock()
            .await
            .get(&agent.id)
            .cloned()
            .filter(|l| !l.inbox.is_closed())
            .ok_or_else(|| CoreError::Agent(format!("agent {} stopped", agent.name)))?;
        let _gate = self.inner.notice_state.gate.lock().await;
        let _admission = live.inbox.admit.lock().await;
        {
            let live_map = self.inner.live.lock().await;
            if !live_map
                .get(&agent.id)
                .is_some_and(|current| Arc::ptr_eq(current, &live) && !current.inbox.is_closed())
            {
                return Err(CoreError::Conflict(format!("agent {} stopped", agent.name)));
            }
            for message in waiting {
                if message.from.as_ref().is_none_or(MessageSource::is_person) {
                    crate::lock_unpoisoned(&live.inbox.from_person).insert(message.id);
                    if !message.carried.is_empty() {
                        self.inner
                            .notice_state
                            .set_human_carrier(message.id, &message.carried);
                    }
                }
                live.inbox.push((message.id, message.prompt), false);
            }
        }
        self.announce_delivery(agent.id).await;
        Ok(())
    }

    /// The hub is going away: agents running in runtime hosts are left running for the
    /// next hub to take over (their waiting messages with them); the others are stopped.
    pub(crate) async fn leave(&self) {
        crossagents_drivers::host::leave();
        let lives: Vec<(AgentId, Arc<Live>)> = self.inner.live.lock().await.drain().collect();
        for (id, live) in lives {
            if live.session.outlives_hub() {
                if let Some(handler) = &live.permissions {
                    handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::Disconnected).await;
                }
                let _ = live.control.send(Control::Detached);
                continue;
            }
            self.withdraw_waiting(id, &live).await;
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
            set_status(&self.inner.bus, id, AgentStatus::Stopped).await;
        }
    }
}
