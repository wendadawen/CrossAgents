mod queue;
mod steer;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::{DateTime, Utc};
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, DeliveryState, DeliveryStatus, DriverSession, Envelope,
    EventKind, MessageId, MessageSource, NoticeClass, PendingNotice,
};
use crossagents_orchestrator::ContinuationIntent;

use super::inbox::{Delivery, Inbox};
use super::lifecycle::Live;
use super::stream::{ForwardEvents, forward_events, run_turns};
use super::tool_evidence::{SessionOrigin, ToolEvidence};
use super::{Channels, Runtime, TurnSession, publish, set_status};
use crate::runtime::stream_rules::{self, StreamRules};

impl Runtime {
    /// Follows turns that answer a teammate's message, and forwards the answer when the agent
    /// only wrote it (crate::runtime::replies). Agents on a run's task are left out: they report
    /// through the task tools, and their turn texts are not meant for the lead.
    pub(crate) fn watch_replies(self: &Arc<Self>) {
        let this = self.clone();
        let mut events = self.inner.bus.subscribe();
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    // A forward or two may be missed; nothing else depends on it.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                let forward = this
                    .inner
                    .replies
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .on_event(&event.kind, std::time::Instant::now());
                if let Some(forward) = forward {
                    let this = this.clone();
                    tokio::spawn(async move { this.forward_reply(forward).await });
                }
            }
        });
    }

    async fn forward_reply(&self, forward: crate::runtime::replies::Forward) {
        for id in [forward.from, forward.to] {
            if matches!(self.store().claim_of(id).await, Ok(Some(_))) {
                return;
            }
        }
        let Ok(from) = self.store().get_agent(forward.from).await else {
            return;
        };
        let id = MessageId::new();
        let text = format!(
            "Message from {} (id {id}; its answer to your message, forwarded by the hub because it did not send one):\n{}",
            from.name, forward.text
        );
        let envelope = Envelope {
            id,
            from: MessageSource::Agent {
                agent_id: forward.from,
            },
            text,
            reply_to: Some(forward.answers),
            attachments: Vec::new(),
        };
        self.inner
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mark_forwarded(id);
        if let Err(err) = self
            .deliver(forward.to, envelope, false, None, None)
            .await
        {
            tracing::warn!(from = %forward.from, to = %forward.to, error = %err, "cannot forward an answer");
        }
    }

    /// A teammate's message, as the reply tracker needs to know it was sent.
    fn note_send(&self, to: AgentId, envelope: &Envelope) {
        let MessageSource::Agent { agent_id } = envelope.from else {
            return;
        };
        self.inner
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note_send(agent_id, to, std::time::Instant::now());
    }

    /// Whether a person waits on the agent: its running turn answers a person's message,
    /// or one is in line. Work is not given to it ahead of them.
    pub(crate) async fn serving_person(&self, id: AgentId) -> bool {
        let live = self
            .inner
            .live
            .lock()
            .await
            .get(&id)
            .map(|live| live.inbox.serving_person());
        match live {
            Some(serving) => serving,
            None => self
                .inner
                .carried
                .lock()
                .await
                .get(&id)
                .is_some_and(|inbox| inbox.serving_person()),
        }
    }

    /// Whether a turn runs or a message waits.
    pub(crate) async fn is_busy(&self, id: AgentId) -> bool {
        let live = self
            .inner
            .live
            .lock()
            .await
            .get(&id)
            .map(|live| !live.inbox.is_idle());
        match live {
            Some(busy) => busy,
            // Messages carried to a session that has not opened yet are waiting all the same.
            None => self.carried_waiting(id).await,
        }
    }

    /// Whether a message is in line for the agent, asked as one of its turns ends: one
    /// waiting in its inbox (or carried to a session not open yet), or one whose turn has
    /// begun already. The inbox lets the ended turn go before that end is published, so a
    /// running turn here is the next one, started from the line; the turn that ended never
    /// counts.
    pub(crate) async fn has_queued(&self, id: AgentId) -> bool {
        let live = self.inner.live.lock().await.get(&id).map(|live| {
            live.inbox.has_waiting()
                || live
                    .inbox
                    .running
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_some()
        });
        match live {
            Some(queued) => queued,
            None => self.carried_waiting(id).await,
        }
    }

    /// What the agent's session does with messages now, from the same inbox the hub admits
    /// them into. An agent with no session is idle, or still `starting` while its first
    /// session opens.
    pub(crate) async fn delivery_state(&self, agent: &Agent) -> DeliveryStatus {
        self.delivery_snapshot(agent).await.0
    }

    pub(crate) async fn delivery_snapshot(&self, agent: &Agent) -> (DeliveryStatus, Vec<MessageId>) {
        let live_map = self.inner.live.lock().await;
        self.delivery_under_lock(agent, &live_map).await
    }

    async fn delivery_under_lock(
        &self,
        agent: &Agent,
        live_map: &std::collections::HashMap<AgentId, Arc<super::Live>>,
    ) -> (DeliveryStatus, Vec<MessageId>) {
        let inbox = {
            match live_map
                .get(&agent.id)
                .filter(|live| !live.inbox.is_closed())
                .map(|live| live.inbox.clone())
            {
                Some(inbox) => Some(inbox),
                None => self.inner.carried.lock().await.get(&agent.id).cloned(),
            }
        };
        match inbox {
            Some(inbox) => inbox.delivery(),
            None => (DeliveryStatus {
                state: if agent.status == AgentStatus::Starting {
                    DeliveryState::Starting
                } else {
                    DeliveryState::Idle
                },
                queued: 0,
            }, Vec::new()),
        }
    }

    /// Tells clients what the agent's session does with messages now, when that just
    /// changed. The agent is read again, so a status
    /// changed just before this call (`stop`) is the one the state is worked out from.
    pub(super) async fn announce_delivery(&self, id: AgentId) {
        let Ok(agent) = self.store().get_agent(id).await else {
            return;
        };
        let live_map = self.inner.live.lock().await;
        let (delivery, pending) = self.delivery_under_lock(&agent, &live_map).await;
        publish(
            &self.inner.bus,
            EventKind::AgentDeliveryChanged { id, delivery, pending: Some(pending) },
        )
        .await;
    }

    /// Makes `session` the agent's live one: its events are published, its inbox served.
    /// An adopted idle session retains the same physical instance as an adopted running one.
    pub(super) async fn install(
        &self,
        id: AgentId,
        session: Arc<dyn DriverSession>,
        channels: Channels,
        diff_dir: Option<PathBuf>,
        origin: SessionOrigin,
        steer: bool,
    ) -> Result<Arc<Inbox>, CoreError> {
        let Channels {
            account,
            events,
            control_tx,
            control_rx,
            generation,
            credential,
            worker_permission,
        } = channels;
        let adopted = match origin {
            SessionOrigin::Opened => None,
            SessionOrigin::Adopted { running } => running,
        };
        let tool_evidence = match ToolEvidence::open(&self.inner.bus, id, origin).await {
            Ok(evidence) => evidence,
            Err(error) => {
                self.revoke_credential(credential.as_deref()).await;
                session.shutdown().await;
                return Err(error);
            }
        };
        // The stream rules of the agent's workspace, read as its session starts.
        let (rules, witness) = match self.store().get_agent(id).await {
            Ok(agent) => (
                StreamRules::new(stream_rules::load(&agent.cwd)),
                self.witness(&agent).await,
            ),
            Err(_) => (StreamRules::default(), None),
        };
        // Lock `live` before `carried` so `deliver_once` never sees `live == None` after
        // `install` has drained `carried`.
        let inbox = {
            let mut live_map = self.inner.live.lock().await;
            let mut carried_map = self.inner.carried.lock().await;
            let carried = carried_map.remove(&id);
            let inbox = match carried {
                Some(inbox) => {
                    inbox.closed.store(false, Ordering::SeqCst);
                    inbox
                }
                None => Arc::new(Inbox::default()),
            };
            if let Some(parent) = adopted {
                *crate::lock_unpoisoned(&inbox.running) = Some(parent);
                inbox.busy.store(true, Ordering::SeqCst);
                inbox.mark_started(parent);
            }
            let live = Arc::new(Live {
                generation,
                credential: credential.clone(),
                session: session.clone(),
                inbox: inbox.clone(),
                control: control_tx.clone(),
                attachments: session.attachment_support(),
                steer,
            });
            live_map.insert(id, live);
            self.inner
                .starting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            inbox
        };
        tokio::spawn(forward_events(ForwardEvents {
            inbox: inbox.clone(),
            runtime: Arc::downgrade(&self.inner),
            bus: self.inner.bus.clone(),
            id,
            events,
            control: control_rx,
            live: self.inner.live.clone(),
            generation,
            credential,
            setup: self.inner.setup.clone(),
            rules,
            witness,
            account,
            adopted,
            tool_evidence,
        }));
        if adopted.is_none() && inbox.is_idle() {
            set_status(&self.inner.bus, id, AgentStatus::Idle).await;
        }
        tokio::spawn(run_turns(
            TurnSession {
                runtime: Arc::downgrade(&self.inner),
                id,
                generation,
                worker_permission,
                session,
            },
            inbox.clone(),
            control_tx,
            diff_dir,
            adopted,
            self.inner.notice_state.clone(),
            self.store().clone(),
        ));
        Ok(inbox)
    }

    /// Delivers a message, starting the agent if needed.
    pub(crate) async fn send(
        &self,
        id: AgentId,
        text: String,
        from: MessageSource,
    ) -> Result<Delivery, CoreError> {
        self.deliver(id, Envelope::new(from, text), false, None, None)
            .await
    }

    /// Delivers a prepared message (its id fixed by the sender, possibly a reply).
    pub(crate) async fn send_envelope(
        &self,
        id: AgentId,
        envelope: Envelope,
    ) -> Result<Delivery, CoreError> {
        self.note_send(id, &envelope);
        self.deliver(id, envelope, false, None, None).await
    }

    /// Like [`Self::send_envelope`], with the sender's own id for the message: a repeat of
    /// that id gets the first delivery instead of another turn.
    pub(crate) async fn send_envelope_from(
        &self,
        id: AgentId,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, CoreError> {
        self.note_send(id, &envelope);
        self.deliver(id, envelope, false, client_message_id, None)
            .await
    }

    /// Like [`Self::send_envelope`], ahead of everything waiting, interrupting the running
    /// turn.
    pub(crate) async fn send_now_envelope(
        &self,
        id: AgentId,
        envelope: Envelope,
    ) -> Result<Delivery, CoreError> {
        self.note_send(id, &envelope);
        self.deliver(id, envelope, true, None, None).await
    }

    /// [`Self::send_now_envelope`], with the sender's own id: a repeat gets the first
    /// delivery instead of being put ahead a second time.
    pub(crate) async fn send_now_envelope_from(
        &self,
        id: AgentId,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, CoreError> {
        self.note_send(id, &envelope);
        self.deliver(id, envelope, true, client_message_id, None)
            .await
    }

    /// Records a notice, then wakes only when its class says to.
    ///
    /// Silent notices wait for the next wake. Batch notices wake together once the quiet
    /// interval after the latest has passed, or the maximum wait after the earliest,
    /// whichever comes first. Unblock, Decide and RunDone wake at once. A wake is one
    /// message: actions first, then silent changes, each line marked with its class. The
    /// same topic replaces the previous line and keeps `first_at`. Rows are deleted only
    /// when the turn that carried them ends successfully. An archived agent keeps the row
    /// and is not delivered to.
    pub(crate) async fn notify(
        &self,
        id: AgentId,
        topic: &str,
        line: &str,
        class: NoticeClass,
    ) -> Result<(), CoreError> {
        self.record_notice(id, topic, line, class, None).await
    }

    pub(super) async fn notify_continuation(
        &self,
        intent: ContinuationIntent,
        line: &str,
    ) -> Result<(), CoreError> {
        self.record_notice(
            intent.owner,
            &intent.topic(),
            line,
            NoticeClass::Decide,
            Some(intent.version),
        )
        .await
    }

    async fn record_notice(
        &self,
        id: AgentId,
        topic: &str,
        line: &str,
        class: NoticeClass,
        version: Option<DateTime<Utc>>,
    ) -> Result<(), CoreError> {
        let stored = self.store().get_agent(id).await?;
        let _gate = self.inner.notice_state.gate.lock().await;
        let version = version.unwrap_or_else(Utc::now);
        self.store()
            .upsert_pending_notice(&PendingNotice {
                agent: stored.id,
                topic: topic.to_owned(),
                line: line.to_owned(),
                class,
                first_at: version,
                updated_at: version,
                carried_by: None,
                wake_tries: 0,
            })
            .await?;
        publish(
            &self.inner.bus,
            EventKind::NoticeRecorded {
                id: stored.id,
                topic: topic.to_owned(),
                line: line.to_owned(),
                class,
            },
        )
        .await;
        let rows = self.pending_for_delivery(stored.id).await?;
        if stored.archived_at.is_some() {
            return Ok(());
        }
        if self.has_waiting_digest(stored.id).await || self.should_wake(stored.id, &rows) {
            self.sync_digest(&stored, &rows).await?;
        }
        Ok(())
    }
}

/// Delivers a message ahead of everything waiting and interrupts the running turn, so it
/// is the next thing the agent reads.
#[cfg(test)]
impl Runtime {
    pub(crate) async fn send_now(
        &self,
        id: AgentId,
        text: String,
        from: MessageSource,
    ) -> Result<Delivery, CoreError> {
        self.deliver(id, Envelope::new(from, text), true, None, None)
            .await
    }
}
