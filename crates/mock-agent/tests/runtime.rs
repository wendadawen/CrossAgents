//! Agent sessions through the hub's API, against the mock agent.

mod common;

use common::{TestHub, types};
use crossagents_api_types::{AgentStatus, EventKind, StopReason};
use serde_json::{Value, json};

fn turn_completed(e: &crossagents_api_types::Event) -> bool {
    matches!(e.kind, EventKind::AgentTurnCompleted { .. })
}

#[tokio::test]
async fn send_starts_agent_and_streams_answer() {
    let t = TestHub::start().await;
    let alice = t.add_agent("alice", Some("haiku")).await;
    let alice_id = alice.id;
    let mut w = t.watch().await;

    let sent = t.send(alice_id, "hello there").await;
    assert_eq!(sent["queued"], false);

    let done = w.until("turn completed", turn_completed).await;
    let EventKind::AgentTurnCompleted {
        stop_reason,
        message_id,
        ..
    } = done.kind
    else {
        unreachable!()
    };
    assert_eq!(stop_reason, StopReason::EndTurn);
    assert_eq!(message_id.to_string(), sent["message_id"].as_str().unwrap());
    assert_eq!(
        w.output(),
        "echo(model=mock-haiku,mode=bypassPermissions): hello there"
    );

    // Order: status starting -> idle, input, running, turn started, output..., completed.
    let t_ = types(&w.seen);
    let pos = |name: &str| t_.iter().position(|t| *t == name).unwrap();
    assert!(pos("agent.input") < pos("agent.turn_started"));
    assert!(pos("agent.turn_started") < pos("agent.output"));
    assert!(t_.contains(&"agent.usage"));

    w.until("idle", |e| {
        matches!(
            e.kind,
            EventKind::AgentStatusChanged {
                to: AgentStatus::Idle,
                ..
            }
        )
    })
    .await;
    let agent: Value = t.get(&format!("/v1/agents/{alice_id}")).await.json().await.unwrap();
    assert_eq!(agent["status"], "idle");
}

#[tokio::test]
async fn messages_queue_behind_a_running_turn() {
    let t = TestHub::start().await;
    let bob = t.add_agent("bob", None).await;
    let bob_id = bob.id;
    let mut w = t.watch().await;

    let first = t.send(bob_id, "[slow] first").await;
    w.until("first turn started", |e| {
        matches!(e.kind, EventKind::AgentTurnStarted { .. })
    })
    .await;
    let second = t.send(bob_id, "second").await;
    assert_eq!(first["queued"], false);
    assert_eq!(second["queued"], true);

    let resp = t.post(&format!("/v1/agents/{bob_id}/cancel"), json!({})).await;
    assert_eq!(resp.status(), 204);
    let done = w.until("first completed", turn_completed).await;
    assert!(matches!(
        done.kind,
        EventKind::AgentTurnCompleted {
            stop_reason: StopReason::Cancelled,
            ..
        }
    ));
    w.until("second completed", turn_completed).await;
    assert!(w.output().ends_with("second"), "{}", w.output());
}

#[tokio::test]
async fn queued_messages_can_be_withdrawn_or_sent_now() {
    let t = TestHub::start().await;
    let erin = t.add_agent("erin", None).await;
    let erin_id = erin.id;
    let mut w = t.watch().await;

    t.send(erin_id, "[slow] first").await;
    w.until("first turn started", |e| {
        matches!(e.kind, EventKind::AgentTurnStarted { .. })
    })
    .await;
    let second = t.send(erin_id, "second").await;
    t.send(erin_id, "third").await;

    // A waiting message can be taken back, once.
    let path = format!(
        "/v1/agents/{erin_id}/messages/{}",
        second["message_id"].as_str().unwrap()
    );
    assert_eq!(t.delete(&path).await.status(), 204);
    assert_eq!(t.delete(&path).await.status(), 409);

    // `now` interrupts the running turn and goes ahead of "third".
    let resp = t
        .post(
            &format!("/v1/agents/{erin_id}/messages"),
            json!({ "text": "urgent", "now": true }),
        )
        .await;
    assert_eq!(resp.status(), 202);
    let first = w.until("first completed", turn_completed).await;
    assert!(matches!(
        first.kind,
        EventKind::AgentTurnCompleted {
            stop_reason: StopReason::Cancelled,
            ..
        }
    ));
    w.until("urgent completed", turn_completed).await;
    w.until("third completed", turn_completed).await;
    let out = w.output();
    let (urgent, third) = (out.find("urgent").unwrap(), out.find("third").unwrap());
    assert!(urgent < third, "{out}");
    assert!(!out.contains("second"), "{out}");

    let transcript: Value = t
        .get(&format!("/v1/agents/{erin_id}/transcript"))
        .await
        .json()
        .await
        .unwrap();
    let turns: Vec<&Value> = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "turn")
        .collect();
    let inputs: Vec<&str> = turns
        .iter()
        .map(|turn| turn["input"].as_str().unwrap())
        .collect();
    // Taken back before it started: the row stays where it was sent and says so, instead of
    // vanishing on a reload.
    assert_eq!(inputs, ["[slow] first", "second", "third", "urgent"]);
    assert_eq!(turns[1]["withdrawn"], true);
    assert!(turns[1]["started_at"].is_null());
    assert_eq!(turns[3]["from"]["kind"], "human");
}

#[tokio::test]
async fn crash_marks_agent_error_and_restart_works() {
    let t = TestHub::start().await;
    let carol = t.add_agent("carol", None).await;
    let mut w = t.watch().await;
    t.send(carol.id, "[crash]").await;
    w.until("error status", |e| {
        matches!(
            e.kind,
            EventKind::AgentStatusChanged {
                to: AgentStatus::Error,
                ..
            }
        )
    })
    .await;

    // Sending again starts a fresh session.
    t.send(carol.id, "back").await;
    w.until("turn completed", |e| {
        matches!(
            e.kind,
            EventKind::AgentTurnCompleted {
                stop_reason: StopReason::EndTurn,
                ..
            }
        )
    })
    .await;
    assert!(w.output().ends_with("back"));
}

#[tokio::test]
async fn stop_and_delete() {
    let t = TestHub::start().await;
    let dave = t.add_agent("dave", None).await;
    let dave_id = dave.id;
    let resp = t.post(&format!("/v1/agents/{dave_id}/start"), json!({})).await;
    assert_eq!(resp.status(), 200);
    let agent: Value = resp.json().await.unwrap();
    assert_eq!(agent["status"], "idle");

    assert_eq!(
        t.post(&format!("/v1/agents/{dave_id}/stop"), json!({})).await.status(),
        204
    );
    let agent: Value = t.get(&format!("/v1/agents/{dave_id}")).await.json().await.unwrap();
    assert_eq!(agent["status"], "stopped");
    // Cancel needs a running session.
    assert_eq!(
        t.post(&format!("/v1/agents/{dave_id}/cancel"), json!({})).await.status(),
        409
    );

    t.post(&format!("/v1/agents/{dave_id}/start"), json!({})).await;
    let resp = t
        .client
        .delete(format!("{}/v1/agents/{dave_id}", t.base))
        .bearer_auth(&t.hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
}

#[tokio::test]
async fn model_can_be_changed_while_running() {
    let t = TestHub::start().await;
    let gail = t.add_agent("gail", Some("mock-opus")).await;
    let gail_id = gail.id;
    t.post(&format!("/v1/agents/{gail_id}/start"), json!({})).await;
    let resp = t
        .post(&format!("/v1/agents/{gail_id}/model"), json!({ "model": "mock-haiku" }))
        .await;
    assert_eq!(resp.status(), 200);
    let agent: Value = t.get(&format!("/v1/agents/{gail_id}")).await.json().await.unwrap();
    assert_eq!(agent["model"], "mock-haiku");
    assert_eq!(agent["status"], "idle");
    // A blank model goes back to the agent's own default.
    t.post(&format!("/v1/agents/{gail_id}/model"), json!({ "model": " " }))
        .await;
    let agent: Value = t.get(&format!("/v1/agents/{gail_id}")).await.json().await.unwrap();
    assert_eq!(agent["model"], Value::Null);
}

/// A switch of model is a note in the conversation, and the agent hears about it with its
/// next message (the conversation still shows that message as it was sent).
#[tokio::test]
async fn a_model_switch_is_noted_and_told_to_the_agent() {
    let t = TestHub::start().await;
    let hank = t.add_agent("hank", Some("mock-opus")).await;
    let hank_id = hank.id;
    let mut w = t.watch().await;
    t.send(hank_id, "first").await;
    w.until("first turn", turn_completed).await;

    t.post(&format!("/v1/agents/{hank_id}/model"), json!({ "model": "mock-haiku" }))
        .await;
    // The same setting again is not a switch.
    t.post(&format!("/v1/agents/{hank_id}/model"), json!({ "model": "mock-haiku" }))
        .await;
    t.send(hank_id, "second").await;
    w.until("second turn", turn_completed).await;
    t.send(hank_id, "third").await;
    w.until("third turn", turn_completed).await;

    let transcript: Value = t
        .get(&format!("/v1/agents/{hank_id}/transcript"))
        .await
        .json()
        .await
        .unwrap();
    let entries = transcript["entries"].as_array().unwrap();
    let switches: Vec<&Value> = entries
        .iter()
        .filter(|e| e["kind"] == "model_switch")
        .collect();
    assert_eq!(switches.len(), 1, "{transcript}");
    assert_eq!(switches[0]["model"], "mock-haiku");
    assert_eq!(switches[0]["from_model"], "mock-opus");

    let turns: Vec<&Value> = entries.iter().filter(|e| e["kind"] == "turn").collect();
    let said = |i: usize| -> String {
        turns[i]["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "output" && i["stream"] == "text")
            .map(|i| i["text"].as_str().unwrap())
            .collect()
    };
    assert_eq!(turns[1]["input"], "second");
    assert!(
        said(1).contains(
            "[CrossAgents] From this message on you run on model mock-haiku (was mock-opus)"
        ),
        "{}",
        said(1)
    );
    assert!(said(1).ends_with("second"), "{}", said(1));
    // Told once.
    assert!(!said(2).contains("[CrossAgents]"), "{}", said(2));
}

#[tokio::test]
async fn unknown_plugin_is_rejected_and_plugins_are_listed() {
    let t = TestHub::start().await;
    let resp = t
        .post(
            "/v1/agents",
            json!({ "name": "x", "plugin": "nope", "role": "worker", "cwd": t.home.path().display().to_string() }),
        )
        .await;
    assert_eq!(resp.status(), 400);
    let plugins: Value = t.get("/v1/plugins").await.json().await.unwrap();
    let names: Vec<&str> = plugins["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "antigravity",
            "claude",
            "codebuddy",
            "codex",
            "cursor",
            "mock",
            "qoder",
        ]
    );
}

#[tokio::test]
async fn failing_launch_reports_error() {
    let t = TestHub::start().await;
    let resp = t
        .post(
            "/v1/agents",
            json!({
                "name": "eve", "plugin": "mock", "role": "worker",
                "cwd": t.home.path().display().to_string(),
                "config": { "command": ["definitely-not-a-real-program-xyz"] }
            }),
        )
        .await;
    assert_eq!(resp.status(), 201);
    let eve: Value = resp.json().await.unwrap();
    let eve_id = eve["id"].as_str().unwrap();
    let resp = t.post(&format!("/v1/agents/{eve_id}/start"), json!({})).await;
    assert_eq!(resp.status(), 502);
    let agent: Value = t.get(&format!("/v1/agents/{eve_id}")).await.json().await.unwrap();
    assert_eq!(agent["status"], "error");
}

#[tokio::test]
async fn hub_shutdown_stops_sessions() {
    let t = TestHub::start().await;
    let frank = t.add_agent("frank", None).await;
    t.post(&format!("/v1/agents/{}/start", frank.id), json!({})).await;
    t.hub.shutdown();
    tokio::time::timeout(common::wait_limit(), t.hub.wait())
        .await
        .expect("hub did not stop")
        .unwrap();
}

#[tokio::test]
async fn transcript_groups_the_conversation_by_turn() {
    let t = TestHub::start().await;
    let dave = t.add_agent("dave", Some("haiku")).await;
    let dave_id = dave.id;
    let erin = t.add_agent("erin", None).await;
    let mut w = t.watch().await;
    let sent = t.send(dave_id, "first").await;
    w.until("turn completed", turn_completed).await;
    t.send(erin.id, "not dave's").await;
    w.until("erin's turn completed", turn_completed).await;

    let transcript: Value = t
        .get(&format!("/v1/agents/{dave_id}/transcript"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(transcript["agent"]["name"], "dave");
    assert_eq!(transcript["driver"], "acp-generic");
    assert_eq!(transcript["capabilities"]["streaming"], true);
    let turns: Vec<&Value> = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "turn")
        .collect();
    assert_eq!(turns.len(), 1, "{transcript}");
    assert_eq!(turns[0]["message_id"], sent["message_id"]);
    assert_eq!(turns[0]["input"], "first");
    assert_eq!(turns[0]["stop_reason"], "end_turn");
    let text: String = turns[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "output" && i["stream"] == "text")
        .map(|i| i["text"].as_str().unwrap())
        .collect();
    assert_eq!(text, "echo(model=mock-haiku,mode=bypassPermissions): first");
    assert!(transcript["usage"]["size"].as_u64().is_some());
    let head = w.seen.iter().map(|e| e.seq).max().unwrap();
    assert!(transcript["last_seq"].as_u64().unwrap() >= head);

    let resp = t.get("/v1/agents/nobody/transcript").await;
    assert_eq!(resp.status(), 404);
}

/// The mock agent's driver reports no diffs; the hub works out what each turn changed.
#[tokio::test]
async fn hub_works_out_each_turns_diff() {
    let t = TestHub::start().await;
    let repo = common::git_repo();
    let fay = t.add_agent_in("fay", None, "worker", repo.path()).await;
    let fay_id = fay.id;
    let mut w = t.watch().await;

    let first = t.send(fay_id, "[write notes.txt=one\\ntwo] done").await;
    w.until("first turn", turn_completed).await;
    let second = t.send(fay_id, "just reading").await;
    w.until("second turn", turn_completed).await;

    let diff_event = w
        .seen
        .iter()
        .find_map(|e| match &e.kind {
            EventKind::AgentTurnDiff {
                message_id, source, ..
            } => Some((*message_id, *source)),
            _ => None,
        })
        .expect("a turn_diff event");
    assert_eq!(
        diff_event.0.map(|m| m.to_string()).as_deref(),
        first["message_id"].as_str()
    );
    assert_eq!(diff_event.1, Some(crossagents_api_types::DiffSource::Hub));

    let transcript: Value = t
        .get(&format!("/v1/agents/{fay_id}/transcript"))
        .await
        .json()
        .await
        .unwrap();
    let turns: Vec<&Value> = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "turn")
        .collect();
    assert_eq!(turns[0]["diff"]["source"], "hub", "{transcript}");
    assert_eq!(turns[0]["diff"]["files"][0]["path"], "notes.txt");
    assert_eq!(turns[0]["diff"]["added"], 2);
    // A read-only turn shows nothing.
    assert!(turns[1].get("diff").is_none(), "{transcript}");

    let path = format!(
        "/v1/agents/{fay_id}/turns/{}/diff",
        first["message_id"].as_str().unwrap()
    );
    let body: Value = t.get(&path).await.json().await.unwrap();
    assert!(body["diff"].as_str().unwrap().contains("+two"), "{body}");
    assert_eq!(body["stat"]["files"][0]["path"], "notes.txt");
    let none = format!(
        "/v1/agents/{fay_id}/turns/{}/diff",
        second["message_id"].as_str().unwrap()
    );
    assert_eq!(t.get(&none).await.status(), 404);
}

#[tokio::test]
async fn events_can_be_filtered_by_agent() {
    let t = TestHub::start().await;
    let frank = t.add_agent("frank", None).await;
    let gina = t.add_agent("gina", None).await;
    let mut w = t.watch().await;
    t.send(frank.id, "a").await;
    w.until("turn completed", turn_completed).await;
    t.send(gina.id, "b").await;
    w.until("gina's turn completed", turn_completed).await;

    let body = t
        .get(&format!("/v1/events?agent={}&follow=false", frank.id))
        .await
        .text()
        .await
        .unwrap();
    let events: Vec<crossagents_api_types::Event> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(|d| serde_json::from_str(d.trim()).unwrap())
        .collect();
    assert!(events.iter().any(turn_completed));
    assert!(events.iter().all(|e| e.kind.agent_id() == Some(frank.id)));

    let resp = t.get("/v1/events?agent=nobody&follow=false").await;
    assert_eq!(resp.status(), 404);
    let resp = t.get("/v1/events?agent=frank&follow=false").await;
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn profile_route_is_deleted_and_agent_has_no_legacy_fields() {
    let t = TestHub::start().await;
    let cwd = t.home.path().display().to_string();
    let resp = t
        .post("/v1/agents", json!({ "name": "ada", "plugin": "mock", "cwd": cwd }))
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let ada: Value = resp.json().await.unwrap();
    assert!(ada.get("profile").is_none(), "{ada}");
    assert!(ada.get("role").is_none(), "{ada}");
    assert!(ada.get("node").is_none(), "{ada}");

    let resp = t
        .post(
            &format!("/v1/agents/{}/profile", ada["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    assert_eq!(resp.status(), 404);
}
