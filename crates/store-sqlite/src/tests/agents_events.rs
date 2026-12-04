use chrono::Utc;
use crossagents_core::{
    AgentId, AgentStatus, CoreError, EventKind, MessageId, MessageSource, NoticeClass, OutputStream,
    RunId, StopReason, Store, TaskId, TaskStatus,
};

use super::agent;
use crate::{SqliteStore, time_from};

mod search;

#[tokio::test]
async fn agent_crud() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let alice = agent("alice");
    store.insert_agent(&alice).await.unwrap();
    store.insert_agent(&agent("bob")).await.unwrap();

    assert_eq!(store.get_agent(alice.id).await.unwrap(), alice);
    assert!(matches!(
        store.get_agent(AgentId::new()).await,
        Err(CoreError::NotFound { kind: "agent", .. })
    ));
    let names: Vec<_> = store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["alice", "bob"]);

    store
        .update_agent_status(alice.id, AgentStatus::Idle)
        .await
        .unwrap();
    let updated = store.get_agent(alice.id).await.unwrap();
    assert_eq!(updated.status, AgentStatus::Idle);

    store.delete_agent(alice.id).await.unwrap();
    assert!(matches!(
        store.get_agent(alice.id).await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.delete_agent(alice.id).await,
        Err(CoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn duplicate_name_conflicts() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    store.insert_agent(&agent("alice")).await.unwrap();
    assert!(matches!(
        store.insert_agent(&agent("alice")).await,
        Err(CoreError::Conflict(_))
    ));
}

#[tokio::test]
async fn events_are_sequenced_and_paged() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut seqs = Vec::new();
    for i in 0..5 {
        let kind = if i % 2 == 0 {
            EventKind::HubStopping
        } else {
            EventKind::HubStarted {
                version: i.to_string(),
            }
        };
        seqs.push(store.append_event(kind).await.unwrap().seq);
    }
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(store.latest_event_seq().await.unwrap(), seqs[4]);

    let page = store.events_since(seqs[1], 2).await.unwrap();
    assert_eq!(page.iter().map(|e| e.seq).collect::<Vec<_>>(), &seqs[2..4]);
    assert_eq!(page[0].kind, EventKind::HubStopping);
    assert_eq!(
        page[1].kind,
        EventKind::HubStarted {
            version: "3".into()
        }
    );
}

#[tokio::test]
async fn agent_events_uses_indexed_agent_id_across_event_kinds() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let alice = agent("alice");
    let bob = agent("bob");

    store
        .append_event(EventKind::HubStarted {
            version: "0.1".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentCreated {
            agent: alice.clone(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentCreated { agent: bob.clone() })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentSessionStarted {
            id: alice.id,
            session_id: "sess-a1".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::NoticeRecorded {
            id: alice.id,
            topic: "t".into(),
            line: "hello".into(),
            class: NoticeClass::Silent,
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::TaskStatusChanged {
            run_id: RunId::new(),
            id: TaskId::new(),
            key: "k1".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(alice.id),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::ReminderFired {
            owner: bob.id,
            reminder_id: "r1".into(),
            note: "ping".into(),
        })
        .await
        .unwrap();

    let alice_events = store.agent_events(alice.id, 0, 50).await.unwrap();
    assert_eq!(alice_events.len(), 4);
    assert!(
        alice_events
            .iter()
            .all(|e| e.kind.agent_id() == Some(alice.id))
    );
    assert_eq!(
        store.last_session_id(alice.id).await.unwrap().as_deref(),
        Some("sess-a1")
    );

    let after_first = store
        .agent_events(alice.id, alice_events[0].seq, 2)
        .await
        .unwrap();
    assert_eq!(after_first.len(), 2);
    assert_eq!(after_first[0].seq, alice_events[1].seq);

    let bob_events = store.agent_events(bob.id, 0, 50).await.unwrap();
    assert_eq!(bob_events.len(), 2);
}

#[tokio::test]
async fn data_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let alice = agent("alice");
    {
        let store = SqliteStore::open(&path).await.unwrap();
        store.insert_agent(&alice).await.unwrap();
        store
            .append_event(EventKind::AgentCreated {
                agent: alice.clone(),
            })
            .await
            .unwrap();
        store.close().await;
    }
    let store = SqliteStore::open(&path).await.unwrap();
    assert_eq!(store.list_agents().await.unwrap(), vec![alice.clone()]);
    let events = store.events_since(0, 10).await.unwrap();
    assert_eq!(events[0].kind, EventKind::AgentCreated { agent: alice });
    store.close().await;
}

#[tokio::test]
async fn conversation_activity_is_the_latest_persisted_event_across_reopen() {
    use crossagents_core::store::SessionIdentity;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let alice = agent("activity-alice");
    let member = agent("activity-member");
    let empty = agent("activity-empty");
    let (alice_at, member_at);
    {
        let store = SqliteStore::open(&path).await.unwrap();
        store.insert_agent(&alice).await.unwrap();
        store.insert_team_agent(&member).await.unwrap();
        store.insert_agent(&empty).await.unwrap();
        let output = |id| EventKind::AgentOutput { id, stream: OutputStream::Text, text: "working".into() };
        alice_at = store.append_event(output(alice.id)).await.unwrap().ts;
        let late = store.append_event(output(alice.id)).await.unwrap();
        // A later sequence may carry an earlier clock reading; it cannot move activity back.
        sqlx::query("UPDATE events SET ts = ? WHERE seq = ?")
            .bind((alice_at - chrono::Duration::seconds(1)).to_rfc3339())
            .bind(late.seq as i64)
            .execute(&store.pool).await.unwrap();
        member_at = store.append_event(EventKind::AgentToolOutput {
            id: member.id, tool_call_id: "tool".into(), text: "working".into(),
        }).await.unwrap().ts;
        for subject in [&alice, &member, &empty] {
            store.update_agent_topic(subject.id, Some("renamed")).await.unwrap();
            store.append_event(EventKind::AgentUpdated {
                agent: store.get_agent(subject.id).await.unwrap(),
            }).await.unwrap();
            store.append_event(EventKind::AgentStatusChanged {
                id: subject.id, from: AgentStatus::Stopped, to: AgentStatus::Idle,
            }).await.unwrap();
        }
        let roster = store.roster_snapshot().await.unwrap();
        assert_eq!(roster.len(), 3);
        for (subject, identity, activity) in [
            (&alice, SessionIdentity::Solo, Some(alice_at)),
            (&member, SessionIdentity::Team(None), Some(member_at)),
            (&empty, SessionIdentity::Solo, None),
        ] {
            let entry = roster.iter().find(|entry| entry.agent.id == subject.id).unwrap();
            assert_eq!(entry.agent, store.get_agent(subject.id).await.unwrap());
            assert_eq!(entry.identity, identity);
            assert_eq!(entry.last_activity_at, activity);
        }
        store.set_agent_archived(member.id, Some(Utc::now())).await.unwrap();
        store.close().await;
    }
    let store = SqliteStore::open(&path).await.unwrap();
    let roster = store.roster_snapshot().await.unwrap();
    assert_eq!(roster.len(), 3);
    let alice_entry = roster.iter().find(|entry| entry.agent.id == alice.id).unwrap();
    assert_eq!(alice_entry.last_activity_at, Some(alice_at));
    assert_eq!(alice_entry.identity, SessionIdentity::Solo);
    let member_entry = roster.iter().find(|entry| entry.agent.id == member.id).unwrap();
    assert_eq!(member_entry.last_activity_at, Some(member_at));
    assert_eq!(member_entry.identity, SessionIdentity::Team(None));
    assert!(member_entry.agent.archived_at.is_some());

    store.delete_agent(member.id).await.unwrap();
    assert!(store.roster_snapshot().await.unwrap().iter().all(|entry| entry.agent.id != member.id));
    store.close().await;
}

#[tokio::test]
async fn conversation_activity_classification_matches_persisted_events() {
    use crossagents_core::{
        HumanItem, HumanItemKind, HumanItemStatus, PermissionDecision, QueuedReason, ToolDetail,
        ToolStatus,
    };

    let store = SqliteStore::open_in_memory().await.unwrap();
    let alice = agent("activity");
    let id = alice.id;
    let message_id = MessageId::new();
    store.insert_agent(&alice).await.unwrap();
    use crossagents_core::event::ToolOrphanReason;
    use crossagents_core::tool_lifecycle::{
        ApprovalDelivery, ApprovalGrantReason, ApprovalKey, ApprovalRequestId, ApprovalResolution,
        ApprovalScope, DeliveryEvidence, SessionInstanceId, ToolCallKey, ToolLifecycle,
    };
    let session_instance_id = SessionInstanceId::new();
    let approval = ApprovalKey {
        agent_id: id,
        session_instance_id,
        message_id: None,
        request_id: ApprovalRequestId::new(),
    };
    let active = vec![
        EventKind::AgentInput {
            id,
            message_id,
            text: "input".into(),
            queued: true,
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: vec![],
            notices: vec![],
            queued_reason: None,
        },
        EventKind::AgentInputUpdated {
            id,
            message_id,
            text: "edited".into(),
        },
        EventKind::AgentInputWithdrawn { id, message_id },
        EventKind::AgentSteered {
            id,
            message_id,
            parent_message_id: None,
            text: "steer".into(),
            from: None,
            attachments: vec![],
        },
        EventKind::AgentSteerRead { id, message_id },
        EventKind::AgentTurnStarted { id, message_id },
        EventKind::AgentOutput {
            id,
            stream: OutputStream::Text,
            text: "output".into(),
        },
        EventKind::AgentToolCall {
            id,
            tool_call_id: "tc-1".into(),
            title: "tool".into(),
            kind: None,
            status: ToolStatus::Pending,
        },
        EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: "tc-1".into(),
            title: None,
            status: Some(ToolStatus::Completed),
        },
        EventKind::AgentToolOutput {
            id,
            tool_call_id: "tc-1".into(),
            text: "output".into(),
        },
        EventKind::AgentToolDetail {
            id,
            tool_call_id: "tc-1".into(),
            detail: ToolDetail::default(),
        },
        EventKind::AgentToolObserved {
            id,
            key: ToolCallKey {
                agent_id: id,
                session_instance_id,
                message_id,
                vendor_call_id: "tc-2".into(),
            },
            started: true,
            title: Some("tool".into()),
            kind: None,
            lifecycle: Some(ToolLifecycle::Running),
            output_delta: None,
            detail_snapshot: None,
        },
        EventKind::AgentTurnDiff {
            id,
            diff: String::new(),
            message_id: None,
            source: None,
        },
        EventKind::AgentPermission {
            id,
            kind: "tool".into(),
            title: "permission".into(),
            decision: PermissionDecision::Allow,
        },
        EventKind::AgentApprovalResolved {
            id,
            key: approval.clone(),
            kind: "tool".into(),
            title: "permission".into(),
            resolution: ApprovalResolution::Allowed {
                reason: ApprovalGrantReason::Policy,
                scope: ApprovalScope::Once,
            },
            link: None,
        },
        EventKind::AgentApprovalDelivered {
            id,
            key: approval,
            delivery: ApprovalDelivery {
                action: PermissionDecision::Allow,
                evidence: DeliveryEvidence::Written,
            },
            link: None,
        },
        EventKind::AgentCompacted { id },
        EventKind::AgentTurnCompleted {
            id,
            message_id,
            stop_reason: StopReason::EndTurn,
        },
        EventKind::AgentToolUsed {
            id,
            tool: "tool".into(),
            ok: true,
        },
        EventKind::AgentMcpRequest { key: crossagents_core::tool_lifecycle::McpRequestKey { agent_id: id, session_instance_id: None, request_id: crossagents_core::tool_lifecycle::McpRequestId::new() }, tool: Some("whoami".into()), lifecycle: ToolLifecycle::Pending },
        EventKind::AgentMcpExecution { key: crossagents_core::tool_lifecycle::McpExecutionKey { request: crossagents_core::tool_lifecycle::McpRequestKey { agent_id: id, session_instance_id: None, request_id: crossagents_core::tool_lifecycle::McpRequestId::new() }, execution_id: crossagents_core::exec::ExecutionId::new() }, tool: "whoami".into(), lifecycle: ToolLifecycle::Running },
    ];
    let item = HumanItem {
        id: "question".into(),
        kind: HumanItemKind::Question,
        from: id,
        run_id: None,
        task_id: None,
        text: "Proceed?".into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    };
    let inactive = vec![
        EventKind::AgentUpdated {
            agent: alice.clone(),
        },
        EventKind::AgentStatusChanged {
            id,
            from: AgentStatus::Stopped,
            to: AgentStatus::Idle,
        },
        EventKind::AgentSessionStarted {
            id,
            session_id: "session".into(),
        },
        EventKind::AgentToolSession {
            id,
            session_instance_id,
            vendor_session_id: Some("session".into()),
            message_id: None,
        },
        EventKind::AgentToolTurn {
            id,
            session_instance_id,
            message_id,
            vendor_turn_id: Some("turn".into()),
        },
        EventKind::AgentToolOrphan {
            id,
            session_instance_id,
            vendor_session_id: Some("session".into()),
            vendor_turn_id: Some("turn".into()),
            vendor_request_id: None,
            vendor_call_id: Some("orphan".into()),
            reason: ToolOrphanReason::MissingStart,
            lifecycle: None,
        },
        EventKind::AgentDeliveryChanged {
            id,
            delivery: crossagents_core::DeliveryStatus::default(),
            pending: Some(vec![]),
        },
        EventKind::AgentUsage {
            id,
            used: 1,
            size: 100,
            cost_usd: None,
            tokens: None,
        },
        EventKind::AgentContext { id, parts: vec![] },
        EventKind::AgentRound {
            id,
            message_ids: vec![message_id],
            sources: vec![],
            notices: vec![],
            tokens: None,
            tools: vec![],
            decided: false,
            prompt_via_file: false,
        },
        EventKind::AgentInputRefused {
            id,
            message_id,
            text: "refused".into(),
            reason: QueuedReason::NoActiveTurn,
            from: None,
        },
        EventKind::AgentError {
            id,
            message: "error".into(),
        },
        EventKind::HumanAsked { item: item.clone() },
        EventKind::HumanAnswered { item },
    ];

    // The positive cases are independent typed fixtures.
    let mut expected_types: Vec<_> = active.iter().map(EventKind::type_name).collect();
    expected_types.sort_unstable();
    let mut actual_types = EventKind::CONVERSATION_ACTIVITY_TYPES.to_vec();
    actual_types.sort_unstable();
    assert_eq!(actual_types, expected_types);

    let start = time_from("2026-11-29T16:17:00+00:00").unwrap();
    let mut expected_at = None;
    for (index, (kind, advances)) in active
        .into_iter()
        .map(|kind| (kind, true))
        .chain(inactive.into_iter().map(|kind| (kind, false)))
        .enumerate()
    {
        let event = store.append_event(kind.clone()).await.unwrap();
        // Exercise real persisted time ordering at sub-millisecond precision.
        let at = start + chrono::Duration::nanoseconds(index as i64);
        sqlx::query("UPDATE events SET ts = ? WHERE seq = ?")
            .bind(at.to_rfc3339())
            .bind(event.seq as i64)
            .execute(&store.pool)
            .await
            .unwrap();
        if advances {
            expected_at = Some(at);
        }
        let replayed = store.agent_events(id, event.seq - 1, 1).await.unwrap();
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].kind, kind);
        assert_eq!(replayed[0].ts, at);
        assert_eq!(replayed[0].kind.agent_id(), Some(id));
        let roster = store.roster_snapshot().await.unwrap();
        assert_eq!(roster[0].last_activity_at, expected_at, "{}", kind.type_name());
    }
}

#[tokio::test]
async fn agent_updated_at_defaults_and_advances_on_activity() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut a = agent("nova");
    let past = time_from("2026-01-01T00:00:00Z").unwrap();
    a.created_at = past;
    a.updated_at = past;
    store.insert_agent(&a).await.unwrap();

    // NULL updated_at falls back to created_at on read.
    sqlx::query("UPDATE agents SET updated_at = NULL WHERE id = ?")
        .bind(a.id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    let fallback = store.get_agent(a.id).await.unwrap();
    assert_eq!(fallback.updated_at, past);

    // Appending an AgentInput event bumps updated_at.
    let ev1 = store
        .append_event(EventKind::AgentInput {
            id: a.id,
            message_id: MessageId::new(),
            text: "hello".into(),
            queued: false,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        })
        .await
        .unwrap();
    let after_input = store.get_agent(a.id).await.unwrap();
    assert_eq!(after_input.updated_at, ev1.ts);
    assert!(after_input.updated_at > past);

    // Appending AgentTurnCompleted bumps updated_at again.
    let ev2 = store
        .append_event(EventKind::AgentTurnCompleted {
            id: a.id,
            message_id: MessageId::new(),
            stop_reason: StopReason::EndTurn,
        })
        .await
        .unwrap();
    let after_turn = store.get_agent(a.id).await.unwrap();
    assert_eq!(after_turn.updated_at, ev2.ts);
}

#[tokio::test]
async fn timeline_events_merges_agent_and_shared_lifecycle_events_in_seq_order() {
    use crossagents_core::{ClaimRole, Handoff, HandoffId, HandoffKind, RunStatus};
    let store = SqliteStore::open_in_memory().await.unwrap();
    let lead = agent("lead");
    let worker = agent("worker");
    store.insert_agent(&lead).await.unwrap();
    store.insert_agent(&worker).await.unwrap();
    let mut run = super::finished_run();
    run.planner = lead.id;
    run.status = RunStatus::Running;
    run.config.worker = worker.id;
    let task_id = TaskId::new();
    let e1 = store
        .append_event(EventKind::RunCreated {
            run: Box::new(run.clone()),
        })
        .await
        .unwrap();
    let e2 = store
        .append_event(EventKind::AgentSegmentStarted {
            id: worker.id,
            run_id: run.id,
            task_id,
            key: "a".into(),
            title: "Task A".into(),
            role: ClaimRole::Worker,
            session_id: None,
        })
        .await
        .unwrap();
    let e3 = store
        .append_event(EventKind::TaskHandedOff {
            run_id: run.id,
            handoff: Handoff {
                id: HandoffId::new(),
                run_id: run.id,
                task_id,
                task_key: "a".into(),
                kind: HandoffKind::Assign,
                from: Some(lead.id),
                from_name: Some("lead".into()),
                to: worker.id,
                to_name: "worker".into(),
                template: None,
                reason: None,
                goal: "do a".into(),
                files: Vec::new(),
                summary: None,
                decisions: Vec::new(),
                open_questions: Vec::new(),
                context_tokens: None,
                fresh: false,
                outcome: None,
                at: Utc::now(),
            },
        })
        .await
        .unwrap();
    let e4 = store
        .append_event(EventKind::RunStatusChanged {
            id: run.id,
            from: RunStatus::Running,
            to: RunStatus::Completed,
            note: None,
        })
        .await
        .unwrap();
    assert!(store.agent_events(lead.id, 0, 50).await.unwrap().is_empty());
    let lead_seqs: Vec<u64> = store
        .timeline_events(lead.id, 0, 50)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(lead_seqs, vec![e1.seq, e3.seq, e4.seq]);
    let paged: Vec<u64> = store
        .timeline_events(lead.id, e1.seq, 50)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(paged, vec![e3.seq, e4.seq]);
    let worker_seqs: Vec<u64> = store
        .timeline_events(worker.id, 0, 50)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(worker_seqs, vec![e1.seq, e2.seq, e3.seq, e4.seq]);
}
