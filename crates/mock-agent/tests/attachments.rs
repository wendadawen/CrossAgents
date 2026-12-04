//! Messages with files: stored by hash,
//! described in events and the transcript, readable back, passed on to the agent (here an
//! ACP mock: text inline, images as image blocks when it declares them), refused with the
//! reason when the agent does not take the kind, and removed with the agent.

mod common;

use common::{MOCK_AGENT, TestHub};
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};

#[tokio::test]
async fn files_travel_with_a_message() {
    let t = TestHub::start().await;
    let alice = t.add_agent("alice", Some("haiku")).await;
    let alice_id = alice.id;
    let mut w = t.watch().await;

    // "notes" and "\x89PNG", base64.
    t.post_expect(
            &format!("/v1/agents/{alice_id}/messages"),
            json!({
                "text": "look at these",
                "attachments": [
                    { "name": "notes.md", "mime": "text/markdown", "data": "bm90ZXM=" },
                    { "name": "C:\\shots\\ui.png", "mime": "image/png", "data": "iVBORw==" },
                ],
            }), 202).await;
    w.turn_completed().await;

    // The agent got the text file inline and the image as an image block.
    let output = w.output();
    assert!(output.contains("look at these"), "{output}");
    assert!(
        output.contains("<file name=\"notes.md\">\nnotes\n</file>"),
        "{output}"
    );
    assert!(output.contains("[image image/png 4 bytes]"), "{output}");

    let transcript: Value = t.transcript(alice_id).await;
    // The ACP mock declares images, and says nothing about documents.
    assert_eq!(transcript["driver"], "acp-generic");
    assert_eq!(
        transcript["capabilities"]["attachments"],
        json!({ "image": true, "pdf": false, "text": true })
    );
    let first_turn = transcript["messages"]
        .as_array()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    let files = first_turn["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[1]["name"], "ui.png");
    let id = files[1]["id"].as_str().unwrap();
    let path = std::path::PathBuf::from(files[1]["path"].as_str().unwrap());
    assert!(
        path.starts_with(t.home.path().join("attachments")),
        "{path:?}"
    );

    let content: Value = t.get_json(&format!("/v1/agents/{alice_id}/attachments/{id}")).await;
    assert_eq!(content["data"], "iVBORw==");
    assert_eq!(content["mime"], "image/png");
    assert_eq!(
        t.get(&format!("/v1/agents/{alice_id}/attachments/..%2Ftoken"))
            .await
            .status(),
        404
    );

    // Refused types and sizes say why.
    let resp = t.post_expect(
            &format!("/v1/agents/{alice_id}/messages"),
            json!({ "text": "x", "attachments": [{ "name": "a.exe", "mime": "application/x-msdownload", "data": "TVo=" }] }), 400).await;
    assert!(resp.text().await.unwrap().contains("cannot be sent"));

    // Removing the agent takes its files with it.
    assert!(path.exists());
    assert_eq!(t.delete(&format!("/v1/agents/{alice_id}")).await.status(), 204);
    assert!(!path.parent().unwrap().exists(), "{path:?}");
}

/// An ACP agent that declares no image support: images are refused with the reason before
/// anything is stored, while text still goes.
#[tokio::test]
async fn what_the_agent_does_not_take_is_refused_not_dropped() {
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "mock-text".into(),
            PluginConfig {
                command: vec![MOCK_AGENT.to_owned(), "--no-images".into()],
                models: vec!["mock-opus".into()],
                model_env: None,
                ..PluginConfig::default()
            },
        );
    })
    .await;
    let agent: Value = t.post_json_expect(
            "/v1/agents",
            json!({
                "name": "bob", "plugin": "mock-text", "model": "mock-opus",
                "cwd": t.home.path().display().to_string(),
            }), 201).await;
    let bob_id = agent["id"].as_str().unwrap();

    // Before it has said anything the hub does not know what it takes.
    let transcript: Value = t.transcript(bob_id).await;
    assert!(transcript["capabilities"]["attachments"].is_null());

    // A text message starts it; it declares text only.
    let mut w = t.watch().await;
    assert_eq!(
        t.post(&format!("/v1/agents/{bob_id}/messages"), json!({ "text": "hello" }))
            .await
            .status(),
        202
    );
    w.turn_completed().await;
    let transcript: Value = t.transcript(bob_id).await;
    assert_eq!(
        transcript["capabilities"]["attachments"],
        json!({ "image": false, "pdf": false, "text": true })
    );

    // An image is refused with a reason naming the file, the kind and the driver.
    let resp = t.post_expect(
            &format!("/v1/agents/{bob_id}/messages"),
            json!({
                "text": "and this",
                "attachments": [{ "name": "ui.png", "mime": "image/png", "data": "iVBORw==" }],
            }), 400).await;
    let refused = resp.text().await.unwrap();
    assert!(refused.contains("ui.png"), "{refused}");
    assert!(refused.contains("images"), "{refused}");
    assert!(refused.contains("acp-generic"), "{refused}");
    assert!(refused.contains("text"), "{refused}");
    // Nothing was stored for the refused message.
    let dir = t
        .home
        .path()
        .join("attachments")
        .join(bob_id);
    assert!(!dir.exists(), "{dir:?}");
    // A PDF is not declared either.
    let resp = t.post_expect(
            &format!("/v1/agents/{bob_id}/messages"),
            json!({
                "text": "also this",
                "attachments": [{ "name": "spec.pdf", "mime": "application/pdf", "data": "JVBERg==" }],
            }), 400).await;
    assert!(resp.text().await.unwrap().contains("PDFs"));
}

/// Files given when a run starts go to its lead with the kickoff.
#[tokio::test]
async fn files_given_with_a_run_reach_its_lead() {
    let t = TestHub::start().await;
    let boss = t.add_team_agent("boss", Some("haiku")).await;
    let mut w = t.watch().await;
    t.post_expect(
            "/v1/works",
            json!({
                "request": "Make it look like the screenshot.",
                "planner": boss.id,
                "attachments": [{ "name": "mock.png", "mime": "image/png", "data": "iVBORw==" }],
            }), 201).await;
    w.turn_completed().await;
    let output = w.output();
    assert!(
        output.contains("Make it look like the screenshot."),
        "{output}"
    );
    assert!(output.contains("[image image/png 4 bytes]"), "{output}");

    // The same checks as a message: a file messages cannot carry stops the run.
    let other = t.add_team_agent("other-boss", Some("haiku")).await;
    t.post_expect(
            "/v1/works",
            json!({
                "request": "x",
                "planner": other.id,
                "attachments": [{ "name": "a.exe", "mime": "application/x-msdownload", "data": "TVo=" }],
            }), 400).await;
}

/// A standalone chat is carried on from the start page: it is offered when no workspace is
/// picked (each chat lives in its own `<home>/chats/<id>`, so no workspace lists it), and the
/// message that carries it on takes files like any other.
#[tokio::test]
async fn a_standalone_chat_is_offered_and_carried_on_with_files() {
    let t = TestHub::start().await;
    // No cwd: a chat of its own.
    let chat: Value = t.post_json_expect(
            "/v1/agents",
            json!({ "name": "Cleo", "plugin": "mock", "model": "haiku", "cwd": "" }), 201).await;
    // One that works in a workspace is not a standalone chat.
    t.add_agent("Wes", Some("haiku")).await;

    let listed: Value = t.get_json("/v1/session-candidates").await;
    let names: Vec<&str> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["agent"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Cleo"], "{listed}");
    assert_eq!(listed["sessions"][0]["reason"], Value::Null, "{listed}");

    let mut w = t.watch().await;
    t.post_expect(
            &format!("/v1/agents/{}/messages", chat["id"].as_str().unwrap()),
            json!({
                "text": "about this file",
                "attachments": [{ "name": "notes.md", "mime": "text/markdown", "data": "bm90ZXM=" }],
            }), 202).await;
    w.turn_completed().await;
    let output = w.output();
    assert!(
        output.contains("<file name=\"notes.md\">\nnotes\n</file>"),
        "{output}"
    );
}
