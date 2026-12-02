use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossagents_core::{
    AgentId, AgentStatus, CoreError, Envelope, EventKind, MessageId, Prompt, QueuedReason,
};
use tokio::sync::Notify;

use crate::runtime::inbox::{ClientClaim, ClientEntry, Delivery, Inbox, Settled, UNKNOWN_REPEAT};
use crate::runtime::lifecycle::Live;
use crate::runtime::notices::excerpt;
use crate::runtime::{Runtime, publish, set_status};

enum DeliveryTarget {
    Live(Arc<Live>),
    Pending(Arc<Inbox>),
}

impl Runtime {
    /// The delivery a repeat of `client` already got, or the first claim on that id.
    pub(super) async fn claim_client(
        &self,
        agent: AgentId,
        client: Option<MessageId>,
    ) -> ClientClaim {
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
    pub(super) async fn settle_client(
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

    /// Delivers `envelope`; with a `client_message_id`, a repeat of the same id gets the
    /// first delivery instead of another turn.
    pub(in crate::runtime) async fn deliver(
        &self,
        id: AgentId,
        envelope: Envelope,
        first: bool,
        client_message_id: Option<MessageId>,
        queued_reason: Option<QueuedReason>,
    ) -> Result<Delivery, CoreError> {
        let stored = self.store().get_agent(id).await?;
        let claimed = match self.claim_client(stored.id, client_message_id).await {
            ClientClaim::Repeat(delivery) => return Ok(delivery),
            ClientClaim::RepeatUnknown(_) => {
                return Err(CoreError::OutcomeUnknown(UNKNOWN_REPEAT.into()));
            }
            ClientClaim::First(claimed) => claimed,
        };
        let outcome = self.deliver_once(id, envelope, first, queued_reason).await;
        let settled = match &outcome {
            Ok(delivery) => Settled::Delivery(delivery),
            Err(_) => Settled::Nothing,
        };
        self.settle_client(stored.id, claimed, settled).await;
        outcome
    }

    async fn deliver_once(
        &self,
        id: AgentId,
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
        let stored = self.store().get_agent(id).await?;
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
                let mut starting = self
                    .inner
                    .starting
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                inbox
                    .from_person
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(message_id);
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
    pub(crate) async fn promote(
        &self,
        id: AgentId,
        message_id: MessageId,
    ) -> Result<Delivery, CoreError> {
        let agent = self.store().get_agent(id).await?;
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
