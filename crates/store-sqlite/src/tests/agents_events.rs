use std::path::PathBuf;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, EventKind, MessageId, MessageSource, NameSource,
    NoticeClass, OutputStream, RunId, SessionSearchQuery, StopReason, Store, TaskId, TaskStatus,
};

use super::agent;
use crate::{SqliteStore, time_from};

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
async fn session_search_indexes_english_cjk_streaming_chunks_and_filters() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let now = Utc::now();
    let make_agent = |name: &str, cwd: &str, archived: bool| Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: NameSource::Chosen,
        plugin: "codex-native".into(),
        driver: None,
        model: Some("gpt-5.4".into()),
        cwd: PathBuf::from(cwd),
        home: PathBuf::from(cwd),
        status: AgentStatus::Idle,
        config: serde_json::Value::Null,
        topic: None,
        archived_at: archived.then_some(now),
        created_at: now,
        updated_at: now,
    };
    let a1 = make_agent("alpha", "C:\\work\\proj-a", false);
    let a2 = make_agent("beta", "C:\\work\\proj-b", true);
    store.insert_agent(&a1).await.unwrap();
    store.insert_agent(&a2).await.unwrap();

    let m1 = MessageId::new();
    let m2 = MessageId::new();
    store
        .append_event(EventKind::AgentInput {
            id: a1.id,
            message_id: m1,
            text: "请帮我检查 WebRTC 分块传输音频的逻辑".into(),
            queued: false,
            queued_reason: None,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentTurnStarted {
            id: a1.id,
            message_id: m1,
        })
        .await
        .unwrap();
    // Streamed output chunks should merge into one searchable document.
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "已生成语音回复，路径是 ".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "out/tts_demo.mp3，可以直接播放。".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentInput {
            id: a2.id,
            message_id: m2,
            text: "archived WebRTC note".into(),
            queued: false,
            queued_reason: None,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
        })
        .await
        .unwrap();

    // English FTS5 trigram match
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            include_archived: false,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].agent_id, a1.id);
    assert_eq!(hits[0].message_id, Some(m1));
    assert_eq!(hits[0].role, "user");

    // Short 2-char Chinese substring match across merged streaming chunks
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "语音".into(),
            include_archived: false,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].role, "assistant");
    assert!(hits[0].snippet.contains("tts_demo.mp3"));

    // Include archived returns both sessions
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);

    // CWD filter matches normalized slash paths
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "WebRTC".into(),
            cwd: Some("C:/work/proj-b".into()),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].agent_id, a2.id);

    // Special characters never break FTS5 syntax
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "\"tts_demo.mp3\" (OR)".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.len() <= 1);

    // Deleting an agent cleans up its search index rows
    store.delete_agent(a1.id).await.unwrap();
    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "tts_demo".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(hits.is_empty());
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

#[tokio::test]
async fn concurrent_search_sessions_serializes_sync_without_duplicate_text() {
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("concurrent_search.db");
    let store = Arc::new(SqliteStore::open(&path).await.unwrap());
    let a1 = agent("gamma");
    store.insert_agent(&a1).await.unwrap();
    let m1 = MessageId::new();
    store
        .append_event(EventKind::AgentTurnStarted {
            id: a1.id,
            message_id: m1,
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "unique_part_one ".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "unique_part_two".into(),
        })
        .await
        .unwrap();

    let query = SessionSearchQuery {
        query: "unique_part_two".into(),
        include_archived: true,
        limit: 10,
        ..Default::default()
    };
    let (r1, r2, r3, r4) = tokio::join!(
        store.search_sessions(&query),
        store.search_sessions(&query),
        store.search_sessions(&query),
        store.search_sessions(&query),
    );
    for res in [r1, r2, r3, r4] {
        let hits = res.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].agent_id, a1.id);
    }

    let doc_text: String = sqlx::query_scalar(
        "SELECT text FROM session_search_docs WHERE agent_id = ? AND role = 'assistant'",
    )
    .bind(a1.id.to_string())
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(doc_text, "unique_part_one unique_part_two");
}

#[tokio::test]
async fn incremental_search_sync_preserves_active_turn_across_queued_input_and_completion() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a1 = agent("delta");
    let a2 = agent("epsilon");
    store.insert_agent(&a1).await.unwrap();
    store.insert_agent(&a2).await.unwrap();

    let m1 = MessageId::new();
    let m2 = MessageId::new();
    let m3 = MessageId::new();

    let input_ev = |id: AgentId, message_id: MessageId, text: &str, queued: bool| EventKind::AgentInput {
        id,
        message_id,
        text: text.into(),
        queued,
        queued_reason: None,
        from: Some(MessageSource::Human),
        reply_to: None,
        thread: None,
        reply_excerpt: None,
        attachments: Vec::new(),
        notices: Vec::new(),
    };

    // Sync 1: m1 starts, then m2 is queued while m1 is still running.
    store
        .append_event(input_ev(a1.id, m1, "sync1_prompt_one", false))
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentTurnStarted {
            id: a1.id,
            message_id: m1,
        })
        .await
        .unwrap();
    store
        .append_event(input_ev(a1.id, m2, "sync1_queued_two", true))
        .await
        .unwrap();
    // Agent a2 only has AgentInput (no AgentTurnStarted) to verify fallback behavior.
    store
        .append_event(input_ev(a2.id, m3, "sync1_fallback_prompt", false))
        .await
        .unwrap();

    let warm = store
        .search_sessions(&SessionSearchQuery {
            query: "sync1_prompt_one".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(warm.len(), 1);

    // Sync 2: output arrives in a subsequent sync; m1 must still own active_turn (not queued m2).
    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "sync2_answer_for_m1".into(),
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::AgentOutput {
            id: a2.id,
            stream: OutputStream::Text,
            text: "sync2_fallback_reply".into(),
        })
        .await
        .unwrap();

    let hits = store
        .search_sessions(&SessionSearchQuery {
            query: "sync2_answer_for_m1".into(),
            agent: Some(a1.id),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message_id, Some(m1));

    let fallback_hits = store
        .search_sessions(&SessionSearchQuery {
            query: "sync2_fallback_reply".into(),
            agent: Some(a2.id),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(fallback_hits.len(), 1);
    assert_eq!(fallback_hits[0].message_id, Some(m3));

    // Sync 3: completing m1 clears active_turn on the next incremental sync.
    store
        .append_event(EventKind::AgentTurnCompleted {
            id: a1.id,
            message_id: m1,
            stop_reason: StopReason::EndTurn,
        })
        .await
        .unwrap();
    let _ = store
        .search_sessions(&SessionSearchQuery {
            query: "sync2_answer_for_m1".into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();

    store
        .append_event(EventKind::AgentOutput {
            id: a1.id,
            stream: OutputStream::Text,
            text: "sync3_post_completion_output".into(),
        })
        .await
        .unwrap();
    let post_hits = store
        .search_sessions(&SessionSearchQuery {
            query: "sync3_post_completion_output".into(),
            agent: Some(a1.id),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(post_hits.len(), 1);
    assert_eq!(post_hits[0].message_id, None);
}

fn text_input(id: AgentId, message_id: MessageId, text: &str) -> EventKind {
    EventKind::AgentInput {
        id,
        message_id,
        text: text.into(),
        queued: false,
        queued_reason: None,
        from: Some(MessageSource::Human),
        reply_to: None,
        thread: None,
        reply_excerpt: None,
        attachments: Vec::new(),
        notices: Vec::new(),
    }
}

fn text_output(id: AgentId, text: &str) -> EventKind {
    EventKind::AgentOutput {
        id,
        stream: OutputStream::Text,
        text: text.into(),
    }
}

fn turn_completed(id: AgentId, message_id: MessageId) -> EventKind {
    EventKind::AgentTurnCompleted {
        id,
        message_id,
        stop_reason: StopReason::EndTurn,
    }
}

async fn search_one(store: &crate::SqliteStore, query: &str) -> Vec<crossagents_core::SessionSearchHit> {
    store
        .search_sessions(&SessionSearchQuery {
            query: query.into(),
            include_archived: true,
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_turn_completed_inside_one_sync_batch_ends_the_active_turn() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("zeta");
    store.insert_agent(&a).await.unwrap();
    let m1 = MessageId::new();
    for kind in [
        text_input(a.id, m1, "batch_prompt_text"),
        EventKind::AgentTurnStarted { id: a.id, message_id: m1 },
        text_output(a.id, "batch_answer_before_done"),
        turn_completed(a.id, m1),
        text_output(a.id, "batch_answer_after_done"),
    ] {
        store.append_event(kind).await.unwrap();
    }

    // One sync sees all five events.
    let before = search_one(&store, "batch_answer_before_done").await;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].message_id, Some(m1));
    let after = search_one(&store, "batch_answer_after_done").await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].message_id, None, "the turn was over by then");
}

#[tokio::test]
async fn an_input_before_the_last_completion_is_not_an_active_turn_after_a_resync() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("eta");
    store.insert_agent(&a).await.unwrap();
    let m1 = MessageId::new();
    // An input that never gets a `turn_started` (the fallback case), then its completion.
    store.append_event(text_input(a.id, m1, "fallback_prompt_text")).await.unwrap();
    assert_eq!(search_one(&store, "fallback_prompt_text").await.len(), 1);
    store.append_event(turn_completed(a.id, m1)).await.unwrap();
    assert!(search_one(&store, "fallback_prompt_text").await.len() == 1);

    // This sync starts from a stored cursor past the completion.
    store.append_event(text_output(a.id, "fallback_late_output")).await.unwrap();
    let late = search_one(&store, "fallback_late_output").await;
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].message_id, None);
}

#[tokio::test]
async fn clearing_a_topic_removes_its_search_document() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("theta");
    store.insert_agent(&a).await.unwrap();
    let with_topic = Agent { topic: Some("quarterly roadmap".into()), ..a.clone() };
    let without_topic = Agent { topic: None, ..a.clone() };

    store.append_event(EventKind::AgentUpdated { agent: with_topic.clone() }).await.unwrap();
    let found = search_one(&store, "roadmap").await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].role, "topic");

    store.append_event(EventKind::AgentUpdated { agent: without_topic.clone() }).await.unwrap();
    assert!(search_one(&store, "roadmap").await.is_empty(), "the cleared topic must not be found");
    let fts_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_search_fts WHERE id = ?")
            .bind(format!("topic:{}", a.id))
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(fts_rows, 0);

    // Set, cleared and set again within one sync: the last word wins.
    let renamed = Agent { topic: Some("hiring plan".into()), ..a.clone() };
    for agent in [with_topic, without_topic, renamed] {
        store.append_event(EventKind::AgentUpdated { agent }).await.unwrap();
    }
    assert_eq!(search_one(&store, "hiring").await.len(), 1);
    assert!(search_one(&store, "roadmap").await.is_empty());
}

#[tokio::test]
async fn delete_agent_prevents_concurrent_or_deferred_fts_reinsertion() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("ephemeral");
    store.insert_agent(&a).await.unwrap();
    let m1 = MessageId::new();
    store
        .append_event(text_input(a.id, m1, "secret_ephemeral_prompt"))
        .await
        .unwrap();
    store
        .append_event(text_output(a.id, "secret_ephemeral_reply"))
        .await
        .unwrap();

    // Concurrent delete + search must serialize on search_sync and leave zero rows behind.
    let (del, res) = tokio::join!(store.delete_agent(a.id), async {
        store
            .search_sessions(&SessionSearchQuery {
                query: "secret_ephemeral_prompt".into(),
                include_archived: true,
                limit: 10,
                ..Default::default()
            })
            .await
    });
    del.unwrap();
    res.unwrap();

    // Even if more events existed or a subsequent sync runs, deleted agent rows never reappear.
    store
        .append_event(text_output(a.id, "post_delete_output"))
        .await
        .unwrap();
    assert!(search_one(&store, "secret_ephemeral_prompt").await.is_empty());
    assert!(search_one(&store, "post_delete_output").await.is_empty());

    let docs_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_search_docs WHERE agent_id = ?")
            .bind(a.id.to_string())
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(docs_count, 0);
    let fts_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_search_fts")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(fts_count, 0);
}

#[tokio::test]
async fn mixed_long_and_short_terms_do_not_drop_matches_past_200_long_docs() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("many-docs");
    store.insert_agent(&a).await.unwrap();

    let target_msg = MessageId::new();
    store
        .append_event(text_input(a.id, target_msg, "deployment pipeline v2 ready"))
        .await
        .unwrap();
    for i in 0..210 {
        store
            .append_event(text_input(
                a.id,
                MessageId::new(),
                &format!("deployment pipeline revision {i}"),
            ))
            .await
            .unwrap();
    }

    let hits = search_one(&store, "deployment v2").await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message_id, Some(target_msg));
}

#[tokio::test]
async fn saturated_indexed_doc_skips_redundant_fts_rewrite() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("long-output");
    store.insert_agent(&a).await.unwrap();
    let m1 = MessageId::new();
    store
        .append_event(EventKind::AgentTurnStarted {
            id: a.id,
            message_id: m1,
        })
        .await
        .unwrap();
    let full_chunk = "saturated_marker ".repeat(128 * 1024 / "saturated_marker ".len() + 1);
    store
        .append_event(text_output(a.id, &full_chunk))
        .await
        .unwrap();

    assert_eq!(search_one(&store, "saturated_marker").await.len(), 1);
    let doc_id = format!("out:{}:{}", a.id, m1);
    let rowid_before: i64 =
        sqlx::query_scalar("SELECT rowid FROM session_search_fts WHERE id = ?")
            .bind(&doc_id)
            .fetch_one(store.pool())
            .await
            .unwrap();

    // Appending after the 128 KiB cap leaves indexed text unchanged, so FTS row is not rewritten.
    store
        .append_event(text_output(a.id, "ignored_tail_token"))
        .await
        .unwrap();
    assert_eq!(search_one(&store, "saturated_marker").await.len(), 1);
    let rowid_after: i64 =
        sqlx::query_scalar("SELECT rowid FROM session_search_fts WHERE id = ?")
            .bind(&doc_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(rowid_after, rowid_before);
}
