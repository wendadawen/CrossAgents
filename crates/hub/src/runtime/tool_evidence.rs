//! Hub-owned correlation and durable settlement of vendor tool observations.

use std::collections::{HashMap, HashSet};

use crossagents_core::driver::{
    DriverToolEvent, DriverToolIdentity, DriverToolObservation, DriverTurnRef,
};
use crossagents_core::event::ToolOrphanReason;
use crossagents_core::tool_lifecycle::{
    LifecycleRecord, MergeResult, SessionInstanceId, ToolCallKey, ToolLifecycle, ToolOutcome,
    UnknownEvidence,
};
use crossagents_core::{AgentId, CoreError, EventBus, EventKind, MessageId, SessionEventKind};

mod approval;
mod correlation;
mod replay;

#[derive(Clone, Copy)]
pub(super) enum SessionOrigin {
    Opened,
    Adopted { running: Option<MessageId> },
}

pub(super) struct ToolEvidence {
    agent: AgentId,
    instance: SessionInstanceId,
    vendor_session: Option<String>,
    turn_sessions: HashMap<MessageId, String>,
    vendor_turns: HashMap<String, MessageId>,
    conflicting_turns: HashSet<String>,
    serial: Option<MessageId>,
    closed_turns: HashMap<MessageId, UnknownEvidence>,
    calls: HashMap<ToolCallKey, LifecycleRecord<ToolCallKey>>,
}

impl ToolEvidence {
    pub(super) fn instance(&self) -> SessionInstanceId {
        self.instance
    }

    fn new(agent: AgentId, instance: SessionInstanceId) -> Self {
        Self {
            agent,
            instance,
            vendor_session: None,
            turn_sessions: HashMap::new(),
            vendor_turns: HashMap::new(),
            conflicting_turns: HashSet::new(),
            serial: None,
            closed_turns: HashMap::new(),
            calls: HashMap::new(),
        }
    }

    /// Observe driver boundaries before dispatching tool events. The runtime supplies the
    /// Hub message only for the prompt it has actually started. For a tool observation, the
    /// return value permits current-turn stream rules only after its matched evidence is saved.
    pub(super) async fn observe(
        &mut self,
        bus: &EventBus,
        running: Option<MessageId>,
        event: &SessionEventKind,
    ) -> Result<bool, CoreError> {
        match event {
            SessionEventKind::Started { session_id } if self.vendor_session.is_none() => {
                self.bind_session(bus, session_id, None).await?;
            }
            SessionEventKind::ToolScopeStarted {
                session_id,
                turn_scoped,
            } => {
                if *turn_scoped {
                    if let Some(message_id) = running {
                        self.bind_session(bus, session_id, Some(message_id)).await?;
                    } else {
                        bus.publish(EventKind::AgentToolOrphan {
                            id: self.agent,
                            session_instance_id: self.instance,
                            vendor_session_id: Some(session_id.clone()),
                            vendor_turn_id: None,
                            vendor_call_id: None,
                            vendor_request_id: None,
                            reason: ToolOrphanReason::MissingTurn,
                            lifecycle: None,
                        })
                        .await?;
                    }
                } else {
                    self.bind_session(bus, session_id, None).await?;
                }
            }
            SessionEventKind::TurnStarted { turn_id } => {
                if let Some(message_id) = running {
                    self.bind_turn(bus, message_id, turn_id.as_deref()).await?;
                }
            }
            SessionEventKind::TurnCompleted { turn_id, .. } => {
                let message = match turn_id {
                    Some(turn) if !self.conflicting_turns.contains(turn) => {
                        self.vendor_turns.get(turn).copied()
                    }
                    Some(_) => None,
                    None => self.serial,
                };
                if let Some(message_id) = message {
                    self.close(
                        bus,
                        Some(message_id),
                        UnknownEvidence::TurnEndedWithoutCompletion,
                    )
                    .await?;
                }
            }
            SessionEventKind::PermissionRequested {
                approval_id,
                request,
                resolution,
                session_id,
                turn,
                call_id,
                ..
            } => {
                let identity = DriverToolIdentity {
                    session_id: session_id.clone(),
                    turn: turn.clone(),
                    request_id: None,
                    call_id: call_id.clone(),
                };
                if let Err(error) = self
                    .approval_resolved(bus, *approval_id, request, *resolution, &identity)
                    .await
                {
                    tracing::warn!(%error, "cannot persist approval resolution");
                }
            }
            SessionEventKind::ApprovalDelivered {
                approval_id,
                delivery,
                session_id,
                turn,
                call_id,
                ..
            } => {
                let identity = DriverToolIdentity {
                    session_id: session_id.clone(),
                    turn: turn.clone(),
                    request_id: None,
                    call_id: call_id.clone(),
                };
                if let Err(error) = self
                    .approval_delivered(bus, *approval_id, *delivery, &identity)
                    .await
                {
                    tracing::warn!(%error, "cannot persist approval transport evidence");
                }
            }
            SessionEventKind::ToolObserved { observation } => {
                let matched = self.tool(bus, observation).await?;
                return Ok(matched.is_some() && matched == running);
            }
            _ => {}
        }
        Ok(true)
    }

    async fn tool(
        &mut self,
        bus: &EventBus,
        observation: &DriverToolObservation,
    ) -> Result<Option<MessageId>, CoreError> {
        let key = match self.key(&observation.identity) {
            Ok(key) => key,
            Err(reason) => {
                self.orphan(bus, observation, reason).await?;
                return Ok(None);
            }
        };
        let (started, title, kind, lifecycle, output_delta, detail_snapshot) =
            match &observation.event {
                DriverToolEvent::Started {
                    title,
                    kind,
                    lifecycle,
                } => (
                    true,
                    Some(title.clone()),
                    kind.clone(),
                    Some(*lifecycle),
                    None,
                    None,
                ),
                DriverToolEvent::Updated { title, lifecycle } => {
                    (false, title.clone(), None, *lifecycle, None, None)
                }
                DriverToolEvent::OutputDelta { text } => {
                    (false, None, None, None, Some(text.clone()), None)
                }
                DriverToolEvent::DetailSnapshot { detail } => {
                    (false, None, None, None, None, Some(detail.clone()))
                }
            };
        let first_start = !self.calls.contains_key(&key);
        let mut record = match (self.calls.get(&key), &observation.event) {
            (Some(record), _) => record.clone(),
            (None, DriverToolEvent::Started { lifecycle, .. }) => {
                LifecycleRecord::new(key.clone(), *lifecycle)
            }
            (None, _) => {
                self.orphan(bus, observation, ToolOrphanReason::MissingStart)
                    .await?;
                return Ok(None);
            }
        };
        if let Some(lifecycle) = lifecycle {
            match record.observe(&key, lifecycle) {
                MergeResult::Conflict => {
                    self.orphan(bus, observation, ToolOrphanReason::ConflictingLifecycle)
                        .await?;
                    return Ok(None);
                }
                MergeResult::Stale => return Ok(None),
                _ => {}
            }
        }
        bus.publish(EventKind::AgentToolObserved {
            id: self.agent,
            key: key.clone(),
            started: first_start,
            title,
            kind,
            lifecycle: lifecycle.map(|_| *record.lifecycle()),
            output_delta,
            detail_snapshot,
        })
        .await?;
        let turn = key.message_id;
        self.calls.insert(key, record);
        if first_start && let Some(evidence) = self.closed_turns.get(&turn).copied() {
            self.close(bus, Some(turn), evidence).await?;
        }
        // A repeated start can refine display metadata but is not a new tool action.
        Ok((!started || first_start).then_some(turn))
    }

    async fn orphan(
        &self,
        bus: &EventBus,
        observation: &DriverToolObservation,
        reason: ToolOrphanReason,
    ) -> Result<(), CoreError> {
        let identity = &observation.identity;
        let lifecycle = match &observation.event {
            DriverToolEvent::Started { lifecycle, .. } => Some(*lifecycle),
            DriverToolEvent::Updated { lifecycle, .. } => *lifecycle,
            _ => None,
        };
        bus.publish(EventKind::AgentToolOrphan {
            id: self.agent,
            session_instance_id: self.instance,
            vendor_session_id: identity.session_id.clone(),
            vendor_turn_id: match &identity.turn {
                DriverTurnRef::Vendor { turn_id } => Some(turn_id.clone()),
                _ => None,
            },
            vendor_call_id: identity.call_id.clone(),
            vendor_request_id: identity.request_id.clone(),
            reason,
            lifecycle,
        })
        .await?;
        Ok(())
    }

    /// Missing completion is evidence of an unknown result, even on a normal turn end.
    /// Confirmed outcomes and late vendor evidence remain authoritative.
    pub(super) async fn close(
        &mut self,
        bus: &EventBus,
        turn: Option<MessageId>,
        evidence: UnknownEvidence,
    ) -> Result<(), CoreError> {
        let lifecycle = ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown { evidence },
        };
        for (key, record) in &mut self.calls {
            if turn.is_some_and(|turn| key.message_id != turn)
                || matches!(record.lifecycle(), ToolLifecycle::Terminal { .. })
            {
                continue;
            }
            bus.publish(EventKind::AgentToolObserved {
                id: self.agent,
                key: key.clone(),
                started: false,
                title: None,
                kind: None,
                lifecycle: Some(lifecycle),
                output_delta: None,
                detail_snapshot: None,
            })
            .await?;
            record.observe(key, lifecycle);
        }
        if let Some(turn) = turn {
            self.closed_turns.entry(turn).or_insert(evidence);
        }
        if turn.is_none() || turn == self.serial {
            self.serial = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
