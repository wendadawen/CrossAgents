use std::sync::Arc;

use crossagents_api_types::ToolDetailTarget;
use crossagents_core::driver::DriverToolIdentity;
use crossagents_core::tool_lifecycle::{FailureEvidence, SuccessEvidence};
use crossagents_core::{DriverKind, StopReason, ToolDetail};
use crossagents_store_sqlite::SqliteStore;

use super::*;

const SUCCESS: ToolLifecycle = ToolLifecycle::Terminal {
    outcome: ToolOutcome::Succeeded {
        evidence: SuccessEvidence::VendorCompleted {
            driver: DriverKind::CodexNative,
        },
    },
};
const FAILURE: ToolLifecycle = ToolLifecycle::Terminal {
    outcome: ToolOutcome::Failed {
        evidence: FailureEvidence::VendorFailed {
            driver: DriverKind::CodexNative,
        },
    },
};

fn identity(turn: &str, call: &str) -> DriverToolIdentity {
    DriverToolIdentity {
        session_id: Some("vendor-session".into()),
        turn: DriverTurnRef::Vendor {
            turn_id: turn.into(),
        },
        request_id: None,
        call_id: Some(call.into()),
    }
}
fn start(identity: &DriverToolIdentity) -> SessionEventKind {
    identity.observe(DriverToolEvent::Started {
        title: "command".into(),
        kind: Some("execute".into()),
        lifecycle: ToolLifecycle::Running,
    })
}
fn update(identity: &DriverToolIdentity, lifecycle: ToolLifecycle) -> SessionEventKind {
    identity.observe(DriverToolEvent::Updated {
        title: None,
        lifecycle: Some(lifecycle),
    })
}

#[tokio::test]
async fn persistent_turn_identity_survives_adoption_and_reused_items() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let agent = AgentId::new();
    let first = MessageId::new();
    let second = MessageId::new();
    let one = identity("first", "same");
    let two = identity("second", "same");
    let bus = EventBus::new(Arc::new(SqliteStore::open(&path).await.unwrap()));
    let mut evidence = ToolEvidence::open(&bus, agent, SessionOrigin::Opened)
        .await
        .unwrap();
    let instance = evidence.instance;
    evidence
        .observe(
            &bus,
            None,
            &SessionEventKind::Started {
                session_id: "vendor-session".into(),
            },
        )
        .await
        .unwrap();
    bus.publish(EventKind::AgentTurnStarted {
        id: agent,
        message_id: first,
    })
    .await
    .unwrap();
    evidence
        .observe(
            &bus,
            Some(first),
            &SessionEventKind::TurnStarted {
                turn_id: Some("first".into()),
            },
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(first), &start(&one))
        .await
        .unwrap();
    let chunks = ["头".repeat(25_000), "尾部\n".to_owned()];
    let mut live = bus.subscribe();
    for text in &chunks {
        evidence
            .observe(
                &bus,
                Some(first),
                &one.observe(DriverToolEvent::OutputDelta { text: text.clone() }),
            )
            .await
            .unwrap();
    }
    let mut output = String::new();
    while let Ok(event) = live.try_recv() {
        if let EventKind::AgentToolObserved {
            key,
            output_delta: Some(text),
            ..
        } = event.kind
        {
            assert_eq!(key.message_id, first);
            output.push_str(&text);
        }
    }
    assert_eq!(output, chunks.concat());
    evidence
        .close(
            &bus,
            Some(first),
            UnknownEvidence::TurnEndedWithoutCompletion,
        )
        .await
        .unwrap();
    bus.publish(EventKind::AgentTurnCompleted {
        id: agent,
        message_id: first,
        stop_reason: StopReason::EndTurn,
    })
    .await
    .unwrap();
    bus.publish(EventKind::AgentTurnStarted {
        id: agent,
        message_id: second,
    })
    .await
    .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &SessionEventKind::TurnStarted {
                turn_id: Some("second".into()),
            },
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(second), &start(&two))
        .await
        .unwrap();
    drop(evidence);
    drop(bus);
    let bus = EventBus::new(Arc::new(SqliteStore::open(&path).await.unwrap()));
    let mut evidence = ToolEvidence::open(
        &bus,
        agent,
        SessionOrigin::Adopted {
            running: Some(second),
        },
    )
    .await
    .unwrap();
    assert_eq!(evidence.instance, instance);
    // Late terminal for the first item refines unknown without touching the second.
    evidence
        .observe(&bus, Some(second), &update(&one, FAILURE))
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(second), &update(&one, ToolLifecycle::Running))
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(second), &update(&one, SUCCESS))
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &update(&identity("third", "same"), SUCCESS),
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &update(&identity("second", "orphan"), SUCCESS),
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &two.observe(DriverToolEvent::OutputDelta {
                text: "before".into(),
            }),
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &two.observe(DriverToolEvent::DetailSnapshot {
                detail: ToolDetail {
                    output: Some("before after".into()),
                    ..Default::default()
                },
            }),
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &two.observe(DriverToolEvent::OutputDelta {
                text: " end".into(),
            }),
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(second), &update(&two, SUCCESS))
        .await
        .unwrap();
    evidence
        .close(
            &bus,
            Some(second),
            UnknownEvidence::TurnEndedWithoutCompletion,
        )
        .await
        .unwrap();
    let events = bus.store().agent_events(agent, 0, 1000).await.unwrap();
    let mut fold = super::super::transcript::Fold::for_agent(agent);
    for event in &events {
        fold.push(event);
    }
    let target = |message_id, call: &str| ToolDetailTarget::Key {
        key: ToolCallKey {
            agent_id: agent,
            session_instance_id: instance,
            message_id,
            vendor_call_id: call.into(),
        },
    };
    let old = fold.tool_call(&target(first, "same")).unwrap();
    let new = fold.tool_call(&target(second, "same")).unwrap();
    assert_eq!(old.lifecycle, FAILURE);
    assert_eq!(old.output.as_deref(), Some(chunks.concat().as_str()));
    assert_eq!(new.lifecycle, SUCCESS);
    assert_eq!(new.output.as_deref(), Some("before after end"));
    assert_eq!(
        new.detail.unwrap().output.as_deref(),
        Some("before after end")
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::AgentToolOrphan { .. }))
            .count(),
        3
    );
    assert!(fold.tool_call(&target(second, "orphan")).is_none());
    let fresh = ToolEvidence::open(&bus, agent, SessionOrigin::Opened)
        .await
        .unwrap();
    assert_ne!(fresh.instance, instance);
}

#[tokio::test]
async fn explicit_protocol_scope_is_distinct_from_resume_handle_and_image_connection() {
    let bus = EventBus::new(Arc::new(SqliteStore::open_in_memory().await.unwrap()));
    let agent = AgentId::new();
    let mut evidence = ToolEvidence::open(&bus, agent, SessionOrigin::Opened)
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            None,
            &SessionEventKind::ToolScopeStarted {
                session_id: "vendor-session".into(),
                turn_scoped: false,
            },
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            None,
            &SessionEventKind::Started {
                session_id: "cursor-acp:vendor-session".into(),
            },
        )
        .await
        .unwrap();
    let first = MessageId::new();
    let second = MessageId::new();
    let third = MessageId::new();
    let mut serial = identity("unused", "same");
    serial.turn = DriverTurnRef::SerialPrompt;
    evidence
        .observe(
            &bus,
            Some(first),
            &SessionEventKind::TurnStarted { turn_id: None },
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(first), &start(&serial))
        .await
        .unwrap();
    evidence
        .close(
            &bus,
            Some(first),
            UnknownEvidence::TurnEndedWithoutCompletion,
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &SessionEventKind::ToolScopeStarted {
                session_id: "ephemeral-image".into(),
                turn_scoped: true,
            },
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(second),
            &SessionEventKind::TurnStarted { turn_id: None },
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(second), &start(&serial))
        .await
        .unwrap(); // wrong scope
    serial.session_id = Some("ephemeral-image".into());
    evidence
        .observe(&bus, Some(second), &start(&serial))
        .await
        .unwrap();
    evidence
        .close(
            &bus,
            Some(second),
            UnknownEvidence::TurnEndedWithoutCompletion,
        )
        .await
        .unwrap();
    evidence
        .observe(
            &bus,
            Some(third),
            &SessionEventKind::TurnStarted { turn_id: None },
        )
        .await
        .unwrap();
    evidence
        .observe(&bus, Some(third), &start(&serial))
        .await
        .unwrap(); // expired image scope
    serial.session_id = Some("vendor-session".into());
    evidence
        .observe(&bus, Some(third), &start(&serial))
        .await
        .unwrap();
    let stored = bus.store().agent_events(agent, 0, 500).await.unwrap();
    assert_eq!(
        stored
            .iter()
            .filter(|event| matches!(
                event.kind,
                EventKind::AgentToolOrphan {
                    reason: ToolOrphanReason::UnmatchedSession,
                    ..
                }
            ))
            .count(),
        2
    );
    assert_eq!(evidence.calls.len(), 3);
    assert_eq!(evidence.vendor_session.as_deref(), Some("vendor-session"));
}

#[tokio::test]
async fn restart_settles_lost_calls_and_ambiguous_vendor_turns_stay_unmatched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let bus = EventBus::new(Arc::new(SqliteStore::open(&path).await.unwrap()));
    let agent = AgentId::new();
    let old_turn = MessageId::new();
    let mut old = ToolEvidence::open(&bus, agent, SessionOrigin::Opened)
        .await
        .unwrap();
    let old_instance = old.instance;
    old.observe(
        &bus,
        None,
        &SessionEventKind::Started {
            session_id: "vendor-session".into(),
        },
    )
    .await
    .unwrap();
    old.observe(
        &bus,
        Some(old_turn),
        &SessionEventKind::TurnStarted {
            turn_id: Some("same-turn".into()),
        },
    )
    .await
    .unwrap();
    old.observe(&bus, Some(old_turn), &start(&identity("same-turn", "call")))
        .await
        .unwrap();
    drop(old);
    drop(bus);

    let bus = EventBus::new(Arc::new(SqliteStore::open(&path).await.unwrap()));
    ToolEvidence::recover_lost(&bus, agent).await.unwrap();
    let restored = ToolEvidence::open(&bus, agent, SessionOrigin::Adopted { running: None })
        .await
        .unwrap();
    assert_eq!(restored.instance, old_instance);
    let old_call = restored.calls.values().next().unwrap();
    assert_eq!(
        *old_call.lifecycle(),
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::HubRestart
            }
        }
    );

    let mut next = ToolEvidence::open(&bus, agent, SessionOrigin::Opened)
        .await
        .unwrap();
    let next_instance = next.instance;
    bus.publish(EventKind::AgentToolSession {
        id: agent,
        session_instance_id: old_instance,
        vendor_session_id: Some("stale-binding".into()),
        message_id: None,
    })
    .await
    .unwrap();
    let first = MessageId::new();
    let second = MessageId::new();
    next.observe(
        &bus,
        None,
        &SessionEventKind::Started {
            session_id: "vendor-session".into(),
        },
    )
    .await
    .unwrap();
    next.observe(
        &bus,
        Some(first),
        &SessionEventKind::TurnStarted {
            turn_id: Some("ambiguous".into()),
        },
    )
    .await
    .unwrap();
    next.observe(
        &bus,
        Some(second),
        &SessionEventKind::TurnStarted {
            turn_id: Some("ambiguous".into()),
        },
    )
    .await
    .unwrap();
    let mut adopted = ToolEvidence::open(
        &bus,
        agent,
        SessionOrigin::Adopted {
            running: Some(second),
        },
    )
    .await
    .unwrap();
    assert_eq!(adopted.instance, next_instance);
    assert_eq!(adopted.vendor_session.as_deref(), Some("vendor-session"));
    assert!(
        !adopted
            .observe(&bus, Some(second), &start(&identity("ambiguous", "call")))
            .await
            .unwrap()
    );
    assert!(adopted.calls.is_empty());
    assert!(
        bus.store()
            .agent_events(agent, 0, 500)
            .await
            .unwrap()
            .iter()
            .any(|event| matches!(
                event.kind,
                EventKind::AgentToolOrphan {
                    reason: ToolOrphanReason::ConflictingTurn,
                    ..
                }
            ))
    );
}
