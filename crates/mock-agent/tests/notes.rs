//! H1-6: shared notes, usage, and agents that run outside the hub.

mod common;

use common::TestHub;
use crossagents_api_types::EventKind;
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

async fn turn(t: &TestHub, w: &mut common::Watcher, agent: &str, text: &str) {
    t.send(agent, text).await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
}

#[tokio::test]
async fn team_notes_are_shared_and_only_authors_delete_them() {
    let t = TestHub::start().await;
    t.add_agent("alice", None).await;
    t.add_agent("bob", None).await;
    let mut w = t.watch().await;

    let write = call(
        "note_write",
        json!({ "key": "style/rust", "text": "Use thiserror for errors.", "scope": "team" }),
    );
    turn(&t, &mut w, "alice", &write).await;
    turn(
        &t,
        &mut w,
        "bob",
        &call("note_read", json!({ "key": "style/rust" })),
    )
    .await;
    assert!(
        w.output().contains("Use thiserror for errors."),
        "{}",
        w.output()
    );
    turn(
        &t,
        &mut w,
        "bob",
        &call("note_list", json!({ "prefix": "style/" })),
    )
    .await;
    assert!(
        w.output().contains("\"key\": \"style/rust\""),
        "{}",
        w.output()
    );
    // Bob did not write it and leads nothing.
    turn(
        &t,
        &mut w,
        "bob",
        &call(
            "note_write",
            json!({ "key": "style/rust", "text": null, "scope": "team" }),
        ),
    )
    .await;
    assert!(
        w.output().contains("only the note's author"),
        "{}",
        w.output()
    );
    turn(
        &t,
        &mut w,
        "alice",
        &call(
            "note_write",
            json!({ "key": "style/rust", "text": null, "scope": "team" }),
        ),
    )
    .await;
    let notes: Value = t.get("/v1/notes?scope=team").await.json().await.unwrap();
    assert!(notes["notes"].as_array().unwrap().is_empty(), "{notes}");
    // Every write and the delete are on record.
    let writes = w
        .seen
        .iter()
        .filter(|e| matches!(e.kind, EventKind::NoteWritten { .. }))
        .count();
    assert_eq!(writes, 2);
}

#[tokio::test]
async fn a_message_to_an_unknown_name_says_who_is_there() {
    let t = TestHub::start().await;
    t.add_agent("alice", None).await;
    t.add_agent("bob", None).await;
    let mut w = t.watch().await;
    turn(
        &t,
        &mut w,
        "alice",
        &call("agent_send", json!({ "to": "robert", "text": "hi" })),
    )
    .await;
    let out = w.output();
    assert!(
        out.contains("teammates now: bob") && out.contains("agent_list"),
        "{out}"
    );
}

#[tokio::test]
async fn usage_reports_spend_and_accounts() {
    let t = TestHub::start().await;
    t.add_agent("alice", None).await;
    let mut w = t.watch().await;
    turn(&t, &mut w, "alice", "warm up").await;
    turn(&t, &mut w, "alice", &call("usage_get", json!({}))).await;
    let out = w.output();
    assert!(
        out.contains("\"by_agent\"") && out.contains("\"accounts\""),
        "{out}"
    );
}
