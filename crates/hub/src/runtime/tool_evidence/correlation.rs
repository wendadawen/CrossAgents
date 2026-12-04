//! Correlate explicit protocol boundaries to Hub-owned message and session identities.

use super::*;

impl ToolEvidence {
    pub(super) async fn bind_session(
        &mut self,
        bus: &EventBus,
        session_id: &str,
        message_id: Option<MessageId>,
    ) -> Result<(), CoreError> {
        if session_id.is_empty() {
            return Ok(());
        }
        let existing = match message_id {
            Some(message_id) => self.turn_sessions.get(&message_id).map(String::as_str),
            None => self.vendor_session.as_deref(),
        };
        if let Some(existing) = existing {
            if existing != session_id {
                bus.publish(EventKind::AgentToolOrphan {
                    id: self.agent,
                    session_instance_id: self.instance,
                    vendor_session_id: Some(session_id.to_owned()),
                    vendor_turn_id: None,
                    vendor_call_id: None,
                    vendor_request_id: None,
                    reason: ToolOrphanReason::UnmatchedSession,
                    lifecycle: None,
                })
                .await?;
            }
            return Ok(());
        }
        bus.publish(EventKind::AgentToolSession {
            id: self.agent,
            session_instance_id: self.instance,
            vendor_session_id: Some(session_id.to_owned()),
            message_id,
        })
        .await?;
        if let Some(message_id) = message_id {
            self.turn_sessions.insert(message_id, session_id.to_owned());
        } else {
            self.vendor_session = Some(session_id.to_owned());
        }
        Ok(())
    }

    pub(super) async fn bind_turn(
        &mut self,
        bus: &EventBus,
        message_id: MessageId,
        vendor_turn_id: Option<&str>,
    ) -> Result<(), CoreError> {
        match vendor_turn_id {
            Some(turn) if turn.is_empty() => return Ok(()),
            Some(turn) if self.vendor_turns.contains_key(turn) => {
                // A duplicate or late start for an existing vendor turn never rebinds it.
                if self.vendor_turns.get(turn) != Some(&message_id) {
                    bus.publish(EventKind::AgentToolOrphan {
                        id: self.agent,
                        session_instance_id: self.instance,
                        vendor_session_id: self.vendor_session.clone(),
                        vendor_turn_id: Some(turn.to_owned()),
                        vendor_call_id: None,
                        vendor_request_id: None,
                        reason: ToolOrphanReason::ConflictingTurn,
                        lifecycle: None,
                    })
                    .await?;
                    self.conflicting_turns.insert(turn.to_owned());
                }
                return Ok(());
            }
            None if self.serial == Some(message_id) => return Ok(()),
            _ => {}
        }
        bus.publish(EventKind::AgentToolTurn {
            id: self.agent,
            session_instance_id: self.instance,
            message_id,
            vendor_turn_id: vendor_turn_id.map(str::to_owned),
        })
        .await?;
        if let Some(vendor_turn_id) = vendor_turn_id {
            self.vendor_turns
                .insert(vendor_turn_id.to_owned(), message_id);
        } else {
            self.serial = Some(message_id);
        }
        Ok(())
    }

    pub(super) fn key(
        &self,
        observation: &DriverToolObservation,
    ) -> Result<ToolCallKey, ToolOrphanReason> {
        let identity = &observation.identity;
        let session = identity
            .session_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or(ToolOrphanReason::MissingSession)?;
        let message_id = match &identity.turn {
            DriverTurnRef::Vendor { turn_id } => {
                if self.conflicting_turns.contains(turn_id) {
                    return Err(ToolOrphanReason::ConflictingTurn);
                }
                self.vendor_turns.get(turn_id).copied()
            }
            DriverTurnRef::SerialPrompt => self.serial,
            DriverTurnRef::Unknown => return Err(ToolOrphanReason::MissingTurn),
        }
        .ok_or(ToolOrphanReason::UnmatchedTurn)?;
        let expected_session = self
            .turn_sessions
            .get(&message_id)
            .map(String::as_str)
            .or(self.vendor_session.as_deref());
        if expected_session != Some(session) {
            return Err(ToolOrphanReason::UnmatchedSession);
        }
        let vendor_call_id = identity
            .call_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .ok_or(ToolOrphanReason::MissingCall)?
            .clone();
        Ok(ToolCallKey {
            agent_id: self.agent,
            session_instance_id: self.instance,
            message_id,
            vendor_call_id,
        })
    }
}
