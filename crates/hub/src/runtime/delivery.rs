use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentKey, AgentStatus, CoreError, DeliveryState, DeliveryStatus, DriverSession,
    Envelope, EventKind, MessageId, MessageSource, NoticeClass, PendingNotice, Prompt,
    QueuedReason,
};
use tokio::sync::Notify;

use super::inbox::{
    ClientClaim, ClientEntry, Delivery, Inbox, Settled, SteerFailure, UNKNOWN_REPEAT,
};
use super::lifecycle::Live;
use super::notices::excerpt;
use super::stream::{forward_events, run_turns};
use super::{Channels, Runtime, publish, set_status};
use crate::runtime::stream_rules::{self, StreamRules};

enum DeliveryTarget {
    Live(Arc<Live>),
    Pending(Arc<Inbox>),
}

impl Runtime {
    /// Follows turns that answer a teammate's message, and forwards the answer when the agent
    /// only wrote it (crate::runtime::replies). Agents on a run's task are left out: they report
    /// through the task tools, and their turn texts are not meant for the lead.
    pub fn watch_replies(self: &Arc<Self>) {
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
                    .unwrap()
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
        let Ok(from) = self.store().get_agent(&AgentKey::Id(forward.from)).await else {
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
        self.inner.replies.lock().unwrap().mark_forwarded(id);
        if let Err(err) = self
            .deliver(&AgentKey::Id(forward.to), envelope, false, None, None)
            .await
        {
            tracing::warn!(from = %forward.from, to = %forward.to, error = %err, "cannot forward an answer");
        }
    }

    /// A teammate's message, as the reply tracker needs to know it was sent.
    async fn note_send(&self, key: &AgentKey, envelope: &Envelope) {
        let MessageSource::Agent { agent_id } = envelope.from else {
            return;
        };
        let to = match key {
            AgentKey::Id(id) => *id,
            other => match self.store().get_agent(other).await {
                Ok(agent) => agent.id,
                Err(_) => return,
            },
        };
        self.inner
            .replies
            .lock()
            .unwrap()
            .note_send(agent_id, to, std::time::Instant::now());
    }

    /// Whether a person waits on the agent: its running turn answers a person's message,
    /// or one is in line. Work is not given to it ahead of them.
    pub async fn serving_person(&self, id: AgentId) -> bool {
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
    pub async fn is_busy(&self, id: AgentId) -> bool {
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
    pub async fn has_queued(&self, id: AgentId) -> bool {
        let live =
            self.inner.live.lock().await.get(&id).map(|live| {
                live.inbox.has_waiting() || live.inbox.running.lock().unwrap().is_some()
            });
        match live {
            Some(queued) => queued,
            None => self.carried_waiting(id).await,
        }
    }

    /// What the agent's session does with messages now, from the same inbox the hub admits
    /// them into. An agent with no session is idle, or still `starting` while its first
    /// session opens.
    pub async fn delivery_state(&self, agent: &Agent) -> DeliveryStatus {
        let inbox = {
            let live_map = self.inner.live.lock().await;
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
            None => DeliveryStatus {
                state: if agent.status == AgentStatus::Starting {
                    DeliveryState::Starting
                } else {
                    DeliveryState::Idle
                },
                queued: 0,
            },
        }
    }

    /// Tells clients what the agent's session does with messages now, when that just
    /// changed. The agent is read again, so a status
    /// changed just before this call (`stop`) is the one the state is worked out from.
    pub(super) async fn announce_delivery(&self, id: AgentId) {
        let Ok(agent) = self.store().get_agent(&AgentKey::Id(id)).await else {
            return;
        };
        let delivery = self.delivery_state(&agent).await;
        publish(
            &self.inner.bus,
            EventKind::AgentDeliveryChanged { id, delivery },
        )
        .await;
    }

    /// Makes `session` the agent's live one: its events are published, its inbox served.
    /// `adopted`: the message whose turn was running when the session was taken over.
    pub(super) async fn install(
        &self,
        id: AgentId,
        session: Arc<dyn DriverSession>,
        channels: Channels,
        diff_dir: Option<PathBuf>,
        adopted: Option<MessageId>,
        steer: bool,
    ) -> Arc<Inbox> {
        let Channels {
            account,
            events,
            control_tx,
            control_rx,
            generation,
        } = channels;
        // The stream rules of the agent's workspace, read as its session starts.
        let (rules, witness) = match self.store().get_agent(&AgentKey::Id(id)).await {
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
            if adopted.is_some() {
                inbox.busy.store(true, Ordering::SeqCst);
            }
            let live = Arc::new(Live {
                generation,
                session: session.clone(),
                inbox: inbox.clone(),
                control: control_tx.clone(),
                attachments: session.attachment_support(),
                steer,
            });
            live_map.insert(id, live);
            self.inner.starting.lock().unwrap().remove(&id);
            inbox
        };
        tokio::spawn(forward_events(
            self.inner.bus.clone(),
            id,
            events,
            control_rx,
            self.inner.live.clone(),
            generation,
            rules,
            witness,
            account,
        ));
        if adopted.is_none() && inbox.is_idle() {
            set_status(&self.inner.bus, id, AgentStatus::Idle).await;
        }
        tokio::spawn(run_turns(
            session,
            inbox.clone(),
            control_tx,
            diff_dir,
            adopted,
            self.inner.notice_state.clone(),
            self.store().clone(),
        ));
        inbox
    }

    /// Delivers a message, starting the agent if needed.
    pub async fn send(
        &self,
        key: &AgentKey,
        text: String,
        from: MessageSource,
    ) -> Result<Delivery, CoreError> {
        self.deliver(key, Envelope::new(from, text), false, None, None)
            .await
    }

    /// Delivers a prepared message (its id fixed by the sender, possibly a reply).
    pub async fn send_envelope(
        &self,
        key: &AgentKey,
        envelope: Envelope,
    ) -> Result<Delivery, CoreError> {
        self.note_send(key, &envelope).await;
        self.deliver(key, envelope, false, None, None).await
    }

    /// Like [`Self::send_envelope`], with the sender's own id for the message: a repeat of
    /// that id gets the first delivery instead of another turn.
    pub async fn send_envelope_from(
        &self,
        key: &AgentKey,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, CoreError> {
        self.note_send(key, &envelope).await;
        self.deliver(key, envelope, false, client_message_id, None)
            .await
    }

    /// Like [`Self::send_envelope`], ahead of everything waiting, interrupting the running
    /// turn.
    pub async fn send_now_envelope(
        &self,
        key: &AgentKey,
        envelope: Envelope,
    ) -> Result<Delivery, CoreError> {
        self.note_send(key, &envelope).await;
        self.deliver(key, envelope, true, None, None).await
    }

    /// [`Self::send_now_envelope`], with the sender's own id: a repeat gets the first
    /// delivery instead of being put ahead a second time.
    pub async fn send_now_envelope_from(
        &self,
        key: &AgentKey,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, CoreError> {
        self.note_send(key, &envelope).await;
        self.deliver(key, envelope, true, client_message_id, None)
            .await
    }

    /// Hands a message to the agent's running turn when its driver can steer, else queues
    /// it for the next one. A steer that cannot go in because the driver has no steer, or
    /// because no turn runs, is queued with that reason; a write that failed is a visible
    /// refusal and is not queued.
    pub async fn steer_envelope(
        &self,
        key: &AgentKey,
        envelope: Envelope,
    ) -> Result<Delivery, SteerFailure> {
        self.steer_envelope_from(key, envelope, None).await
    }

    /// [`Self::steer_envelope`], with the sender's own id for the message: a repeat of
    /// that id gets the first delivery instead of steering again.
    pub async fn steer_envelope_from(
        &self,
        key: &AgentKey,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, SteerFailure> {
        self.note_send(key, &envelope).await;
        let stored = self.store().get_agent(key).await?;
        let claim = self.claim_client(stored.id, client_message_id).await;
        let claimed = match claim {
            ClientClaim::Repeat(delivery) => return Ok(delivery),
            ClientClaim::RepeatUnknown(message_id) => {
                return Err(SteerFailure::Unknown {
                    message_id,
                    error: UNKNOWN_REPEAT.into(),
                });
            }
            ClientClaim::First(claimed) => claimed,
        };
        let outcome = self.steer_once(key, envelope).await;
        // A steer that went in or was queued is this client id's answer from now on; one
        // whose write timed out is answered "unknown" again, never written twice; a refused
        // one frees the id, so the same id can try again.
        let settled = match &outcome {
            Ok(delivery) => Settled::Delivery(delivery),
            Err(SteerFailure::Unknown { message_id, .. }) => Settled::Unknown(*message_id),
            Err(_) => Settled::Nothing,
        };
        self.settle_client(stored.id, claimed, settled).await;
        outcome
    }

    async fn steer_once(
        &self,
        key: &AgentKey,
        envelope: Envelope,
    ) -> Result<Delivery, SteerFailure> {
        let message_id = envelope.id;
        let stored = self.store().get_agent(key).await?;
        let live = if stored.archived_at.is_none() {
            self.inner.live.lock().await.get(&stored.id).cloned()
        } else {
            None
        };
        let live = live.filter(|live| !live.inbox.is_closed());
        let Some(live) = live else {
            // Not live or archived: `deliver` handles starting or rejecting it.
            return self
                .deliver(key, envelope, false, None, None)
                .await
                .map_err(Into::into);
        };
        let running = live.inbox.is_running();
        if !running || !live.steer {
            // Nothing to steer into: the message is the next turn. The reason says which
            // of the two it was.
            let reason = if running {
                QueuedReason::RuntimeNoSteer
            } else {
                QueuedReason::NoActiveTurn
            };
            return self
                .deliver(key, envelope, false, None, Some(reason))
                .await
                .map_err(Into::into);
        }
        // What changed since the last message (model, effort, name) goes with the steered
        // text, but the bubble shows what the person wrote, not the notes. The notes are
        // only consumed if the message really goes in: a queued copy below gets them from
        // `deliver`.
        let (display, sent, consumed) = {
            let notices = self.inner.notices.lock().await;
            match notices.get(&stored.id).filter(|notes| !notes.is_empty()) {
                Some(notes) => {
                    let lines: Vec<&str> = notes.values().map(String::as_str).collect();
                    (
                        envelope.text.clone(),
                        format!("{}\n\n{}", lines.join("\n"), envelope.text),
                        notes.clone(),
                    )
                }
                None => (
                    envelope.text.clone(),
                    envelope.text.clone(),
                    BTreeMap::new(),
                ),
            }
        };
        let prompt = Prompt {
            text: sent,
            attachments: envelope.attachments.clone(),
        };
        match live.session.steer(message_id, &prompt).await {
            Ok(()) => {
                if !consumed.is_empty() {
                    let mut notices = self.inner.notices.lock().await;
                    if let Some(notes) = notices.get_mut(&stored.id) {
                        for topic in consumed.keys() {
                            notes.remove(topic);
                        }
                        if notes.is_empty() {
                            notices.remove(&stored.id);
                        }
                    }
                }
                publish(
                    &self.inner.bus,
                    EventKind::AgentSteered {
                        id: stored.id,
                        message_id,
                        text: display,
                        from: Some(envelope.from),
                        attachments: envelope.attachments,
                    },
                )
                .await;
                Ok(Delivery {
                    message_id,
                    queued: false,
                    queued_reason: None,
                    steered: true,
                })
            }
            Err(err) => {
                match &err {
                    // The driver cannot steer at all, or the turn ended before the write:
                    // the message is clearly not in yet, so it goes to the next turn with
                    // the reason said out loud.
                    CoreError::Unsupported(_) | CoreError::Conflict(_) => {
                        let reason = if matches!(err, CoreError::Unsupported(_)) {
                            QueuedReason::RuntimeNoSteer
                        } else {
                            QueuedReason::NoActiveTurn
                        };
                        tracing::debug!(%message_id, %err, ?reason, "cannot steer; queueing the message");
                        self.deliver(key, envelope, false, None, Some(reason))
                            .await
                            .map_err(Into::into)
                    }
                    // No answer came before the timeout: the CLI may or may not have the
                    // message. It is neither queued nor sent again, and the sender is told
                    // the outcome is unknown, not that it failed
                    CoreError::OutcomeUnknown(_) => {
                        tracing::warn!(%message_id, %err, "a steered message may not have arrived");
                        publish(
                            &self.inner.bus,
                            EventKind::AgentInputRefused {
                                id: stored.id,
                                message_id,
                                text: envelope.text,
                                reason: QueuedReason::OutcomeUnknown,
                            },
                        )
                        .await;
                        Err(SteerFailure::Unknown {
                            message_id,
                            error: err.to_string(),
                        })
                    }
                    // The write failed: nobody can tell whether the CLI saw it, so it is
                    // neither steered nor queued. The sender decides whether to send it
                    // again, and sees the failure.
                    _ => {
                        tracing::warn!(%message_id, %err, "cannot write a steered message");
                        publish(
                            &self.inner.bus,
                            EventKind::AgentInputRefused {
                                id: stored.id,
                                message_id,
                                text: envelope.text,
                                reason: QueuedReason::SteerWriteFailed,
                            },
                        )
                        .await;
                        Err(SteerFailure::Refused {
                            message_id,
                            reason: QueuedReason::SteerWriteFailed,
                            error: err.to_string(),
                        })
                    }
                }
            }
        }
    }

    /// The delivery a repeat of `client` already got, or the first claim on that id.
    async fn claim_client(&self, agent: AgentId, client: Option<MessageId>) -> ClientClaim {
        let Some(client) = client else {
            return ClientClaim::First(None);
        };
        loop {
            let mut clients = self.inner.clients.lock().await;
            match clients.get(agent, client) {
                Some(ClientEntry::Done(delivery)) => return ClientClaim::Repeat(delivery.clone()),
                Some(ClientEntry::Unknown(message_id)) => {
                    return ClientClaim::RepeatUnknown(*message_id);
                }
                Some(ClientEntry::Pending(wait)) => {
                    let wait = wait.clone();
                    drop(clients);
                    // The first send is still in flight: answer with what it found, not
                    // with a second delivery.
                    wait.notified().await;
                }
                None => {
                    let wait = Arc::new(Notify::new());
                    clients.pending(agent, client, wait.clone());
                    return ClientClaim::First(Some((client, wait)));
                }
            }
        }
    }

    /// Keeps what a client id's first send settled to, or frees the id when nothing was
    /// delivered.
    async fn settle_client(
        &self,
        agent: AgentId,
        claimed: Option<(MessageId, Arc<Notify>)>,
        settled: Settled<'_>,
    ) {
        let Some((client, wait)) = claimed else {
            return;
        };
        let mut clients = self.inner.clients.lock().await;
        clients.settle(agent, client, settled);
        drop(clients);
        wait.notify_one();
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
    pub async fn notify(
        &self,
        key: &AgentKey,
        topic: &str,
        line: &str,
        class: NoticeClass,
    ) -> Result<(), CoreError> {
        let stored = self.store().get_agent(key).await?;
        let _gate = self.inner.notice_state.gate.lock().await;
        let now = Utc::now();
        self.store()
            .upsert_pending_notice(&PendingNotice {
                agent: stored.id,
                topic: topic.to_owned(),
                line: line.to_owned(),
                class,
                first_at: now,
                updated_at: now,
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
        let rows = self.store().list_pending_notices(Some(stored.id)).await?;
        if stored.archived_at.is_some() {
            return Ok(());
        }
        if self.has_waiting_digest(stored.id).await || self.should_wake(stored.id, &rows) {
            self.sync_digest(&stored, &rows).await?;
        }
        Ok(())
    }

    /// Delivers a message ahead of everything waiting and interrupts the running turn, so it
    /// is the next thing the agent reads.
    pub async fn send_now(
        &self,
        key: &AgentKey,
        text: String,
        from: MessageSource,
    ) -> Result<Delivery, CoreError> {
        self.deliver(key, Envelope::new(from, text), true, None, None)
            .await
    }

    /// Delivers `envelope`; with a `client_message_id`, a repeat of the same id gets the
    /// first delivery instead of another turn.
    pub(super) async fn deliver(
        &self,
        key: &AgentKey,
        envelope: Envelope,
        first: bool,
        client_message_id: Option<MessageId>,
        queued_reason: Option<QueuedReason>,
    ) -> Result<Delivery, CoreError> {
        let stored = self.store().get_agent(key).await?;
        let claimed = match self.claim_client(stored.id, client_message_id).await {
            ClientClaim::Repeat(delivery) => return Ok(delivery),
            ClientClaim::RepeatUnknown(_) => {
                return Err(CoreError::OutcomeUnknown(UNKNOWN_REPEAT.into()));
            }
            ClientClaim::First(claimed) => claimed,
        };
        let outcome = self.deliver_once(key, envelope, first, queued_reason).await;
        let settled = match &outcome {
            Ok(delivery) => Settled::Delivery(delivery),
            Err(_) => Settled::Nothing,
        };
        self.settle_client(stored.id, claimed, settled).await;
        outcome
    }

    async fn deliver_once(
        &self,
        key: &AgentKey,
        envelope: Envelope,
        first: bool,
        queued_reason: Option<QueuedReason>,
    ) -> Result<Delivery, CoreError> {
        let Envelope {
            id: message_id,
            from,
            text,
            reply_to,
            attachments,
        } = envelope;
        // A reply joins the thread of the message it answers.
        let (thread, reply_excerpt) = match reply_to {
            Some(parent) => match self.store().find_message(parent).await? {
                Some((thread, text)) => (thread.or(Some(parent)), Some(excerpt(&text))),
                None => (Some(parent), None),
            },
            None => (None, None),
        };
        let stored = self.store().get_agent(key).await?;
        if stored.archived_at.is_some() {
            return Err(CoreError::Conflict(format!(
                "{} is archived; its conversation has to be restored before it gets messages",
                stored.name
            )));
        }

        loop {
            let target = {
                let live_map = self.inner.live.lock().await;
                if let Some(live) = live_map
                    .get(&stored.id)
                    .filter(|l| !l.inbox.is_closed())
                    .cloned()
                {
                    DeliveryTarget::Live(live)
                } else {
                    let mut carried_map = self.inner.carried.lock().await;
                    let inbox = carried_map
                        .entry(stored.id)
                        .or_insert_with(|| Arc::new(Inbox::default()))
                        .clone();
                    DeliveryTarget::Pending(inbox)
                }
            };
            let inbox = match &target {
                DeliveryTarget::Live(live) => &live.inbox,
                DeliveryTarget::Pending(inbox) => inbox,
            };
            // Gate before the admission lock: recording a notice takes the gate and then this
            // lock, and the other order deadlocks. A person's message carries pending notices.
            let _human_gate = if from.is_person() {
                Some(self.inner.notice_state.gate.lock().await)
            } else {
                None
            };
            // Deciding whether it waits and putting it in line are one step: two concurrent
            // sends cannot both be told they are next.
            let admission = inbox.admit.lock().await;
            let active_target = {
                let live_map = self.inner.live.lock().await;
                if let Some(live) = live_map
                    .get(&stored.id)
                    .filter(|l| Arc::ptr_eq(&l.inbox, inbox) && !l.inbox.is_closed())
                    .cloned()
                {
                    Some(DeliveryTarget::Live(live))
                } else {
                    let carried_map = self.inner.carried.lock().await;
                    carried_map
                        .get(&stored.id)
                        .is_some_and(|c| Arc::ptr_eq(c, inbox))
                        .then(|| DeliveryTarget::Pending(inbox.clone()))
                }
            };
            let Some(active_target) = active_target else {
                drop(admission);
                drop(_human_gate);
                continue;
            };

            let carried = if _human_gate.is_some() {
                self.absorb_pending_locked(stored.id, Some(inbox)).await
            } else {
                None
            };
            let (queued, queue_reason) = inbox.queue_state();
            let queued_reason = queued_reason.or(queue_reason);
            if let Some(message_id) = carried.as_ref().and_then(|c| c.withdrawn) {
                publish(
                    &self.inner.bus,
                    EventKind::AgentInputWithdrawn {
                        id: stored.id,
                        message_id,
                    },
                )
                .await;
            }
            let spawn_token = if matches!(active_target, DeliveryTarget::Pending(_)) {
                let mut starting = self.inner.starting.lock().unwrap();
                if let std::collections::hash_map::Entry::Vacant(entry) = starting.entry(stored.id)
                {
                    let token = self.inner.starting_seq.fetch_add(1, Ordering::Relaxed);
                    entry.insert(token);
                    Some(token)
                } else {
                    None
                }
            } else {
                None
            };
            if spawn_token.is_some() {
                set_status(&self.inner.bus, stored.id, AgentStatus::Starting).await;
            }
            let notices: Vec<String> = carried
                .as_ref()
                .map(|c| c.lines.clone())
                .unwrap_or_default();
            // Published before the message can start a turn, so clients see the input first.
            publish(
                &self.inner.bus,
                EventKind::AgentInput {
                    id: stored.id,
                    message_id,
                    text: text.clone(),
                    queued,
                    from: Some(from.clone()),
                    reply_to,
                    thread,
                    reply_excerpt,
                    attachments: attachments.clone(),
                    notices,
                    queued_reason,
                },
            )
            .await;
            // What changed since the last message (model, effort, name) is told before it; the
            // conversation shows it as a note of its own (e.g. `agent.model_changed`).
            let mut text = self.with_notices(stored.id, text).await;
            // The notices go after the person's words, as the agent reads them.
            if let Some(carried) = &carried {
                text = format!("{text}\n\n{}", carried.text);
            }
            if from.is_person() {
                inbox.from_person.lock().unwrap().insert(message_id);
            }
            inbox.push((message_id, Prompt { text, attachments }), first);
            if let Some(carried) = &carried {
                self.mark_carried(stored.id, message_id, &carried.rows)
                    .await;
            }
            drop(admission);
            drop(_human_gate);
            // The announcement is what clients show as "busy"/"next"; it reads the inbox, so it
            // says `turn` with the messages behind the running turn, or `starting` for the first.
            self.announce_delivery(stored.id).await;
            if let Some(token) = spawn_token {
                let runtime = self.clone_handle();
                let id = stored.id;
                tokio::spawn(async move {
                    runtime.ensure_started(id, token).await;
                });
            } else if first
                && queued
                && let DeliveryTarget::Live(live) = active_target
            {
                let _ = live.session.interrupt().await;
            }
            return Ok(Delivery::new(message_id, queued, queued_reason));
        }
    }

    /// Moves a message that is still waiting to the front of the line and interrupts the
    /// running turn, so it is the next thing the agent reads. It keeps its id: nothing is
    /// withdrawn and sent again. A message that already
    /// started, or one nobody knows, is a conflict and leaves the queue as it was.
    pub async fn promote(
        &self,
        key: &AgentKey,
        message_id: MessageId,
    ) -> Result<Delivery, CoreError> {
        let agent = self.store().get_agent(key).await?;
        let (inbox, live) = {
            let live_map = self.inner.live.lock().await;
            if let Some(live) = live_map
                .get(&agent.id)
                .filter(|l| !l.inbox.is_closed())
                .cloned()
            {
                (live.inbox.clone(), Some(live))
            } else {
                let Some(inbox) = self.inner.carried.lock().await.get(&agent.id).cloned() else {
                    return Err(CoreError::Conflict(
                        "the message already started, or is unknown".into(),
                    ));
                };
                (inbox, None)
            }
        };
        let admission = inbox.admit.lock().await;
        let Some(queued) = inbox.promote(message_id) else {
            drop(admission);
            return Err(CoreError::Conflict(
                "the message already started, or is unknown".into(),
            ));
        };
        drop(admission);
        if queued && let Some(live) = live {
            let _ = live.session.interrupt().await;
        }
        let reason = queued.then_some(QueuedReason::TurnRunning);
        Ok(Delivery::new(message_id, queued, reason))
    }
}
