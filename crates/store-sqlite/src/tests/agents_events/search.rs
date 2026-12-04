use std::path::PathBuf;

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, EventKind, MessageId, MessageSource, NameSource, OutputStream,
    SessionSearchQuery, StopReason, Store,
};

use super::agent;
use crate::SqliteStore;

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
