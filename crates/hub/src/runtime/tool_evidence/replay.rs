//! Restore the latest physical session's correlations from the durable event ledger.

use super::*;

impl ToolEvidence {
    /// Restore only the most recent physical session. A fresh runtime never inherits its
    /// vendor correlations, even when resuming the same vendor conversation.
    pub(in crate::runtime) async fn open(
        bus: &EventBus,
        agent: AgentId,
        origin: SessionOrigin,
    ) -> Result<Self, CoreError> {
        let previous = Self::restore(bus, agent).await?;
        if let Some(mut previous) = previous {
            if let SessionOrigin::Adopted { running } = origin {
                previous.serial = previous.serial.filter(|message| Some(*message) == running);
                return Ok(previous);
            }
            previous
                .close(bus, None, UnknownEvidence::SessionEndedWithoutCompletion)
                .await?;
        }
        let state = Self::new(agent, SessionInstanceId::new());
        bus.publish(EventKind::AgentToolSession {
            id: agent,
            session_instance_id: state.instance,
            vendor_session_id: None,
            message_id: None,
        })
        .await?;
        Ok(state)
    }

    /// A previous session that could not be adopted can no longer supply its missing results.
    pub(in crate::runtime) async fn recover_lost(
        bus: &EventBus,
        agent: AgentId,
    ) -> Result<(), CoreError> {
        if let Some(mut previous) = Self::restore(bus, agent).await? {
            previous
                .close(bus, None, UnknownEvidence::HubRestart)
                .await?;
        }
        Ok(())
    }

    async fn restore(bus: &EventBus, agent: AgentId) -> Result<Option<Self>, CoreError> {
        let store = bus.store();
        let mut previous: Option<Self> = None;
        let mut after = 0;
        loop {
            let events = store.agent_events(agent, after, 500).await?;
            let Some(last) = events.last() else { break };
            after = last.seq;
            for event in events {
                match event.kind {
                    EventKind::AgentToolSession {
                        session_instance_id,
                        vendor_session_id,
                        message_id,
                        ..
                    } => {
                        // Only the owner-minted instance marker starts a new runtime. A late
                        // binding published by an older forwarder must never replace it.
                        if vendor_session_id.is_none() && message_id.is_none() {
                            previous = Some(Self::new(agent, session_instance_id));
                            continue;
                        }
                        let Some(state) = previous
                            .as_mut()
                            .filter(|state| state.instance == session_instance_id)
                        else {
                            continue;
                        };
                        if let Some(message_id) = message_id {
                            if let Some(session_id) = vendor_session_id {
                                state.turn_sessions.insert(message_id, session_id);
                            }
                        } else {
                            state.vendor_session = vendor_session_id;
                        }
                    }
                    EventKind::AgentToolTurn {
                        session_instance_id,
                        message_id,
                        vendor_turn_id,
                        ..
                    } => {
                        if let Some(state) = previous
                            .as_mut()
                            .filter(|state| state.instance == session_instance_id)
                        {
                            if let Some(vendor_turn_id) = vendor_turn_id {
                                state.vendor_turns.insert(vendor_turn_id, message_id);
                            } else {
                                state.serial = Some(message_id);
                            }
                        }
                    }
                    EventKind::AgentToolObserved {
                        key,
                        lifecycle: Some(lifecycle),
                        started,
                        ..
                    } => {
                        if let Some(state) = previous
                            .as_mut()
                            .filter(|state| state.instance == key.session_instance_id)
                        {
                            if let Some(record) = state.calls.get_mut(&key) {
                                record.observe(&key, lifecycle);
                            } else if started {
                                state
                                    .calls
                                    .insert(key.clone(), LifecycleRecord::new(key, lifecycle));
                            }
                        }
                    }
                    EventKind::AgentToolOrphan {
                        session_instance_id,
                        vendor_turn_id: Some(turn),
                        reason: ToolOrphanReason::ConflictingTurn,
                        ..
                    } => {
                        if let Some(state) = previous
                            .as_mut()
                            .filter(|state| state.instance == session_instance_id)
                        {
                            state.conflicting_turns.insert(turn);
                        }
                    }
                    EventKind::AgentTurnCompleted { message_id, .. } => {
                        if let Some(state) = previous.as_mut() {
                            state
                                .closed_turns
                                .insert(message_id, UnknownEvidence::TurnEndedWithoutCompletion);
                            if state.serial == Some(message_id) {
                                state.serial = None;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(previous)
    }
}
