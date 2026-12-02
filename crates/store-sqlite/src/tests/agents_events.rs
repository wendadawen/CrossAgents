use std::path::PathBuf;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, EventKind, MessageId, MessageSource, NameSource,
    NoticeClass, OutputStream, RunId, SessionSearchQuery, StopReason, Store, TaskId, TaskStatus,
};

use super::agent;
use crate::{SqliteStore, time_from};

#[tokio::test]
async fn agent_legacy_columns_are_ignored_on_read() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let local = agent("local");
    store.insert_agent(&local).await.unwrap();
    sqlx::query("UPDATE agents SET role = 'planner', profile = '{\"avatar\":\"A\"}', node = 'old-node' WHERE id = ?")
        .bind(local.id.to_string())
        .execute(store.pool())
        .await
        .unwrap();
    let back = store.get_agent(local.id).await.unwrap();
    assert_eq!(back, local);
}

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
