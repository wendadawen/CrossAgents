use std::collections::BTreeMap;

use crossagents_core::{CoreError, Envelope, EventKind, MessageId, Prompt, QueuedReason};

use crate::runtime::inbox::{ClientClaim, Delivery, Settled, SteerFailure, UNKNOWN_REPEAT};
use crate::runtime::{Runtime, publish};

impl Runtime {
    /// Hands a message to the agent's running turn when its driver can steer, else queues
    /// it for the next one. A steer that cannot go in because the driver has no steer, or
    /// because no turn runs, is queued with that reason; a write that failed is a visible
    /// refusal and is not queued. With `client_message_id`, a repeat of that id gets the
    /// first delivery instead of steering again.
    pub(crate) async fn steer_envelope_from(
        &self,
        id: crossagents_core::AgentId,
        envelope: Envelope,
        client_message_id: Option<MessageId>,
    ) -> Result<Delivery, SteerFailure> {
        self.note_send(id, &envelope);
        let stored = self.store().get_agent(id).await?;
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
        let outcome = self.steer_once(id, envelope).await;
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
        id: crossagents_core::AgentId,
        envelope: Envelope,
    ) -> Result<Delivery, SteerFailure> {
        let message_id = envelope.id;
        let stored = self.store().get_agent(id).await?;
        let live = if stored.archived_at.is_none() {
            self.inner.live.lock().await.get(&stored.id).cloned()
        } else {
            None
        };
        let live = live.filter(|live| !live.inbox.is_closed());
        let Some(live) = live else {
            // Not live or archived: `deliver` handles starting or rejecting it.
            return self
                .deliver(id, envelope, false, None, None)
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
                .deliver(id, envelope, false, None, Some(reason))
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
                        self.deliver(id, envelope, false, None, Some(reason))
                            .await
                            .map_err(Into::into)
                    }
                    // No answer came before the timeout: the CLI may or may not have the
                    // message. It is neither queued nor sent again, and the sender is told
                    // the outcome is unknown, not that it failed.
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
                            reason: QueuedReason::SteerWriteFailed,
                            error: err.to_string(),
                        })
                    }
                }
            }
        }
    }
}
