//! Agent sessions through the hub's API, against the mock agent.

mod common;

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{TestHub, turn_completed, types};
use crossagents_api_types::{AgentStatus, EventKind, StopReason};
use serde_json::{Value, json};

#[tokio::test]
async fn send_starts_agent_and_streams_answer() {
    let t = TestHub::start().await;
    let alice = t.add_agent("alice", Some("haiku")).await;
    let alice_id = alice.id;
    let mut w = t.watch().await;

    let sent = t.send(alice_id, "hello there").await;
    assert_eq!(sent["queued"], false);

    let done = w.turn_completed().await;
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
    let agent: Value = t.get_json(&format!("/v1/agents/{alice_id}")).await;
    assert_eq!(agent["status"], "idle");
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
    t.post_expect(
            &format!("/v1/agents/{erin_id}/messages"),
            json!({ "text": "urgent", "now": true }), 202).await;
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

    let transcript: Value = t.transcript(erin_id).await;
    let receipts = transcript["messages"].as_array().unwrap();
    let inputs: Vec<&str> = receipts
        .iter()
        .map(|turn| turn["input"].as_str().unwrap())
        .collect();
    // Taken back before it started: the row stays where it was sent and says so, instead of
    // vanishing on a reload.
    assert_eq!(inputs, ["[slow] first", "second", "third", "urgent"]);
    assert_eq!(receipts[1]["withdrawn"], true);
    assert!(!transcript["entries"].as_array().unwrap().iter().any(|entry|
        entry["kind"] == "turn" && entry["message_id"] == receipts[1]["message_id"]));
    assert_eq!(receipts[3]["from"]["kind"], "human");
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
    let agent: Value = t.post_json_expect(&format!("/v1/agents/{dave_id}/start"), json!({}), 200).await;
    assert_eq!(agent["status"], "idle");

    assert_eq!(
        t.post(&format!("/v1/agents/{dave_id}/stop"), json!({})).await.status(),
        204
    );
    let agent: Value = t.get_json(&format!("/v1/agents/{dave_id}")).await;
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
    w.until("idle after first turn", common::agent_idle(hank_id)).await;

    t.post_expect(&format!("/v1/agents/{hank_id}/model"), json!({ "model": "mock-haiku" }), 200).await;
    let agent = t.get_json(&format!("/v1/agents/{hank_id}")).await;
    assert_eq!(agent["model"], "mock-haiku");
    assert_eq!(agent["status"], "idle");
    // The same setting again is not a switch.
    t.post(&format!("/v1/agents/{hank_id}/model"), json!({ "model": "mock-haiku" }))
        .await;
    t.send(hank_id, "second").await;
    w.until("second turn", turn_completed).await;
    t.send(hank_id, "third").await;
    w.until("third turn", turn_completed).await;

    let transcript: Value = t.transcript(hank_id).await;
    let entries = transcript["entries"].as_array().unwrap();
    let switches: Vec<&Value> = entries
        .iter()
        .filter(|e| e["kind"] == "model_switch")
        .collect();
    assert_eq!(switches.len(), 1, "{transcript}");
    assert_eq!(switches[0]["model"], "mock-haiku");
    assert_eq!(switches[0]["from_model"], "mock-opus");

    let turns = common::transcript::turns(&transcript);
    let said = |i: usize| common::transcript::text(turns[i]);
    assert_eq!(transcript["messages"][1]["input"], "second");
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
    // A blank model goes back to the agent's own default.
    t.post(&format!("/v1/agents/{hank_id}/model"), json!({"model": " "})).await;
    assert_eq!(t.get_json(&format!("/v1/agents/{hank_id}")).await["model"], Value::Null);
}

#[tokio::test]
async fn failing_launch_reports_error() {
    let t = TestHub::start().await;
    let eve: Value = t.post_json_expect(
            "/v1/agents",
            json!({
                "name": "eve", "plugin": "mock",
                "cwd": t.home.path().display().to_string(),
                "config": { "command": ["definitely-not-a-real-program-xyz"] }
            }), 201).await;
    let eve_id = eve["id"].as_str().unwrap();
    t.post_expect(&format!("/v1/agents/{eve_id}/start"), json!({}), 502).await;
    let agent: Value = t.get_json(&format!("/v1/agents/{eve_id}")).await;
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
    w.turn_completed().await;
    t.send(erin.id, "not dave's").await;
    w.until("erin's turn completed", turn_completed).await;

    let transcript: Value = t.transcript(dave_id).await;
    assert_eq!(transcript["agent"]["name"], "dave");
    assert_eq!(transcript["driver"], "acp-generic");
    assert_eq!(transcript["capabilities"]["streaming"], true);
    let turns = common::transcript::turns(&transcript);
    assert_eq!(turns.len(), 1, "{transcript}");
    assert_eq!(turns[0]["message_id"], sent["message_id"]);
    assert_eq!(transcript["messages"][0]["input"], "first");
    assert_eq!(turns[0]["stop_reason"], "end_turn");
    let text = common::transcript::text(turns[0]);
    assert_eq!(text, "echo(model=mock-haiku,mode=bypassPermissions): first");
    assert!(transcript["usage"]["size"].as_u64().is_some());
    let head = w.seen.iter().map(|e| e.seq).max().unwrap();
    assert!(transcript["last_seq"].as_u64().unwrap() >= head);

    let resp = t.get("/v1/agents/nobody/transcript").await;
    assert_eq!(resp.status(), 404);
    let events = t.events(&format!("agent={dave_id}&follow=false")).await;
    assert!(events.iter().any(turn_completed));
    assert!(events.iter().all(|e| e.kind.agent_id() == Some(dave_id)));
    for query in ["nobody", "dave"] {
        assert_eq!(t.get(&format!("/v1/events?agent={query}&follow=false")).await.status(), 404);
    }
}

/// The mock agent's driver reports no diffs; the hub works out what each turn changed.
#[tokio::test]
async fn hub_works_out_each_turns_diff() {
    let t = TestHub::start().await;
    let repo = common::git_repo();
    let fay = t.add_agent_in("fay", None, repo.path()).await;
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

    let transcript: Value = t.transcript(fay_id).await;
    let turns = common::transcript::turns(&transcript);
    assert_eq!(turns[0]["diff"]["source"], "hub", "{transcript}");
    assert_eq!(turns[0]["diff"]["files"][0]["path"], "notes.txt");
    assert_eq!(turns[0]["diff"]["added"], 2);
    // A read-only turn shows nothing.
    assert!(turns[1].get("diff").is_none(), "{transcript}");

    let path = format!(
        "/v1/agents/{fay_id}/turns/{}/diff",
        first["message_id"].as_str().unwrap()
    );
    let body: Value = t.get_json(&path).await;
    assert!(body["diff"].as_str().unwrap().contains("+two"), "{body}");
    assert_eq!(body["stat"]["files"][0]["path"], "notes.txt");
    let none = format!(
        "/v1/agents/{fay_id}/turns/{}/diff",
        second["message_id"].as_str().unwrap()
    );
    assert_eq!(t.get(&none).await.status(), 404);
}

const ACCESS_TOKEN_MARK: &str = "very-secret-access";

fn jwt(claims: Value) -> String {
    let enc = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
    format!("{}.{}.sig", enc(&json!({ "alg": "none" })), enc(&claims))
}

/// A logged-in Codex home with one session started by CrossAgents' mock agent.
fn codex_home(dir: &Path) {
    let access =
        jwt(json!({ "exp": chrono::Utc::now().timestamp() + 3600, "mark": ACCESS_TOKEN_MARK }));
    let auth = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "id_token": jwt(json!({
                "email": "person@example.com",
                "https://api.openai.com/auth": { "chatgpt_plan_type": "plus" }
            })),
            "access_token": access,
            "refresh_token": "refresh",
            "account_id": "acct"
        }
    });
    std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
    std::fs::write(
        dir.join("models_cache.json"),
        json!({ "models": [
            { "slug": "strong", "visibility": "list", "priority": 1 },
            { "slug": "cheap", "visibility": "list", "priority": 5 }
        ]})
        .to_string(),
    )
    .unwrap();
    let day = dir.join("sessions/2026/10/21");
    std::fs::create_dir_all(&day).unwrap();
    let lines = [
        json!({ "timestamp": "2026-10-21T02:00:00Z", "type": "session_meta",
                "payload": { "id": "mock-session", "timestamp": "2026-10-21T02:00:00Z", "originator": "crossagents" } }),
        json!({ "timestamp": "2026-10-21T02:00:01Z", "type": "turn_context", "payload": { "model": "cheap" } }),
        json!({ "timestamp": "2026-10-21T02:00:02Z", "type": "event_msg", "payload": { "type": "token_count",
                "info": { "total_token_usage": { "input_tokens": 1000, "cached_input_tokens": 750, "output_tokens": 20, "reasoning_output_tokens": 5 } } } }),
    ];
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(day.join("rollout-x.jsonl"), text.join("\n")).unwrap();
}

/// Answers every request with the same usage document.
async fn usage_server() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/usage", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0; 8192];
            let _ = socket.read(&mut buf).await;
            let body = json!({
                "plan_type": "plus",
                "rate_limit": { "limit_reached": false,
                    "primary_window": { "used_percent": 42, "limit_window_seconds": 18000, "reset_at": 1800000000 } },
                "credits": { "has_credits": false, "unlimited": false, "balance": "0" }
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    url
}

#[tokio::test]
async fn account_status_usage_models_and_binding() {
    let url = usage_server().await;
    let t = TestHub::start_with(|config| {
        config.codex_usage_url = Some(url.clone());
        // The "codex" plugin runs the mock agent, so binding can be checked end to end.
        let mock = config.plugins["mock"].clone();
        config.plugins.insert("codex".into(), mock);
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    codex_home(home.path());

    t.post_expect(
            "/v1/accounts",
            json!({ "id": "codex-main", "provider": "codex", "home": home.path().display().to_string() }), 201).await;

    let status = t.get("/v1/accounts/codex-main/status").await;
    let raw = status.text().await.unwrap();
    assert!(
        !raw.contains(ACCESS_TOKEN_MARK) && !raw.contains("person@"),
        "{raw}"
    );
    let status: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(status["logged_in"], true);
    assert_eq!(status["plan"], "plus");
    assert_eq!(status["source"], "live");
    assert_eq!(status["rate_limits"][0]["used_percent"], 42.0);

    let models: Value = t.get_json("/v1/accounts/codex-main/models").await;
    assert_eq!(models[0]["id"], "strong");

    // An agent bound to the account runs with its CODEX_HOME.
    let cx: Value = t.post_json_expect(
            "/v1/agents",
            json!({ "name": "cx", "plugin": "codex",
                    "cwd": t.home.path().display().to_string(), "config": { "account": "codex-main" } }), 201).await;
    let cx_id = cx["id"].as_str().unwrap();
    let mut w = t.watch().await;
    t.send(cx_id, "[env CODEX_HOME]").await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    assert!(
        w.output()
            .contains(&format!("env CODEX_HOME={}", home.path().display())),
        "{}",
        w.output()
    );
    assert!(w.seen.iter().any(|e| matches!(&e.kind,
        EventKind::AgentSessionStarted { session_id, .. } if session_id == "mock-session")));

    // Its session (id "mock-session") is attributed to it.
    let by_agent: Value = t.get_json("/v1/accounts/codex-main/usage?by=agent").await;
    assert_eq!(by_agent["rows"][0]["key"], "cx");
    assert_eq!(by_agent["rows"][0]["totals"]["cached_input_tokens"], 750);
    assert_eq!(by_agent["total_cache_hit_rate"], 0.75);
    let by_model: Value = t.get_json("/v1/accounts/codex-main/usage?by=model").await;
    assert_eq!(by_model["rows"][0]["key"], "cheap");

    // A codex account cannot run a mock agent.
    t.post_expect(
            "/v1/agents",
            json!({ "name": "bad", "plugin": "mock",
                    "cwd": t.home.path().display().to_string(), "config": { "account": "codex-main" } }), 409).await;

    // Removing the account leaves its files alone.
    let resp = t
        .client
        .delete(format!("{}/v1/accounts/codex-main", t.base))
        .bearer_auth(&t.hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
    assert!(home.path().join("auth.json").exists());
}
