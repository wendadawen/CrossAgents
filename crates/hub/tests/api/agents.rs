use std::time::Duration;

use crossagents_api_types::{Agent, ListAgentsResponse};
use crossagents_hub::HubConfig;
use futures::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::TestHub;

#[tokio::test]
async fn a_started_hub_does_not_install_tool_shims() {
    let t = TestHub::start().await;
    assert!(!t.paths.home.join("shims").exists());
}

#[tokio::test]
async fn health_is_public_and_everything_else_needs_the_token() {
    let t = TestHub::start().await;
    let health: Value = t
        .client
        .get(t.url("/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["status"], "ok");

    let anon = t.client.get(t.url("/v1/agents")).send().await.unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    let body: Value = anon.json().await.unwrap();
    assert_eq!(body["error"]["code"], "unauthorized");

    let wrong = t
        .client
        .get(t.url("/v1/agents"))
        .bearer_auth("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    assert_eq!(
        t.get("/v1/info").send().await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn create_agent_cursor_permission() {
    let t = TestHub::start().await;
    let cwd = t._home.path().display().to_string();
    for (name, plugin, permission) in [
        ("cursor-guard", "cursor", "guard"),
        ("cursor-bypass", "cursor", "bypass"),
        ("claude-guard", "claude", "guard"),
    ] {
        let response = t
            .post("/v1/agents")
            .json(&json!({
                "name": name, "plugin": plugin, "cwd": cwd,
                "config": { "permission": permission }
            }))
            .send()
            .await
            .unwrap();
        if cfg!(windows) && plugin == "cursor" && permission == "guard" {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body: Value = response.json().await.unwrap();
            assert_eq!(
                body["error"]["message"],
                "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)"
            );
        } else {
            assert_eq!(response.status(), StatusCode::CREATED);
            let agent: Agent = response.json().await.unwrap();
            assert_eq!(agent.config["permission"], permission);
        }
    }
    let agents: ListAgentsResponse = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agents.agents.len(), if cfg!(windows) { 2 } else { 3 });
}

#[tokio::test]
async fn agent_lifecycle() {
    let t = TestHub::start().await;
    let created = t.create("alice").await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let alice: Agent = created.json().await.unwrap();
    assert_eq!(alice.name, "alice");

    // A name a person typed is theirs: taken (ignoring case) is a conflict, not "alice 2".
    assert_eq!(t.create("alice").await.status(), StatusCode::CONFLICT);
    assert_eq!(t.create("Alice").await.status(), StatusCode::CONFLICT);
    assert_eq!(t.create("Bad/Name").await.status(), StatusCode::BAD_REQUEST);

    let list: ListAgentsResponse = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.agents, vec![alice.clone()]);

    let by_name = t.get("/v1/agents/alice").send().await.unwrap();
    assert_eq!(by_name.status(), StatusCode::NOT_FOUND);
    let by_id: Agent = t
        .get(&format!("/v1/agents/{}", alice.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_id, alice);

    let deleted = t.delete(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let missing = t.get(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn names_are_for_people() {
    let t = TestHub::start().await;
    assert_eq!(t.create("alice").await.status(), StatusCode::CREATED);
    // Names are for people: spaces and any script are fine; the address is the id.
    assert_eq!(t.create("Nova 2").await.status(), StatusCode::CREATED);
    // No name: the hub makes one up, and says so.
    let made: Value = t
        .post("/v1/agents")
        .json(&json!({ "plugin": "claude", "cwd": "" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(made["name_source"], "generated", "{made}");
    assert!(
        !crossagents_core::names::is_vendor_word(made["name"].as_str().unwrap(), &[]),
        "{made}"
    );
}

#[tokio::test]
async fn bad_cwd_is_rejected() {
    let t = TestHub::start().await;
    let resp = t
        .post("/v1/agents")
        .json(&json!({ "name": "a", "plugin": "claude", "cwd": "/definitely/not/here" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_agent_without_cwd_gets_a_chat_directory() {
    let t = TestHub::start().await;
    let resp = t
        .post("/v1/agents")
        .json(&json!({ "name": "Kai", "topic": "写个冒泡排序", "plugin": "claude", "cwd": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let agent: Value = resp.json().await.unwrap();
    let cwd = std::path::PathBuf::from(agent["cwd"].as_str().unwrap());
    assert!(cwd.is_dir());
    // By id: the name can change.
    let id = agent["id"].as_str().unwrap();
    assert!(cwd.ends_with(format!("chats/{id}")), "{}", cwd.display());
    assert_eq!(agent["topic"], "写个冒泡排序");
}

/// The commands an agent's CLI brings are unknown until a session reports them.
#[tokio::test]
async fn commands_are_unknown_until_a_session_reports_them() {
    let t = TestHub::start().await;
    let quiet: Agent = t.create("quiet").await.json().await.unwrap();

    let body: Value = t
        .get(&format!("/v1/agents/{}/commands", quiet.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["known"], false);
    assert_eq!(body["commands"], json!([]));
    assert!(
        body["note"].as_str().unwrap().contains("还没启动过会话"),
        "{body}"
    );

    assert_eq!(
        t.get("/v1/agents/nobody/commands")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn model_and_effort_are_set_together_and_effort_can_be_cleared() {
    let t = TestHub::start().await;
    let a: Agent = t.create("a").await.json().await.unwrap();
    let set = |body: Value| {
        t.post(&format!("/v1/agents/{}/model", a.id))
            .json(&body)
            .send()
    };

    let agent: Value = set(json!({ "model": "opus", "effort": "high" }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agent["model"], "opus");
    assert_eq!(agent["config"]["effort"], "high");

    // No effort: the model changes, the effort stays.
    let agent: Value = set(json!({ "model": "sonnet" }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agent["model"], "sonnet");
    assert_eq!(agent["config"]["effort"], "high");

    // Empty effort: back to the model's default, also after a reload.
    set(json!({ "model": "sonnet", "effort": "" }))
        .await
        .unwrap();
    let agent: Value = t
        .get(&format!("/v1/agents/{}", a.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        agent["config"].get("effort").is_none(),
        "{}",
        agent["config"]
    );
}

/// Reads SSE `data:` payloads until `n` events have arrived.
async fn read_events(resp: reqwest::Response, n: usize) -> Vec<Value> {
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let mut events = Vec::new();
    while events.len() < n {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("timed out waiting for events")
            .expect("stream ended")
            .unwrap();
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data: ").or(line.strip_prefix("data:")) {
                    events.push(serde_json::from_str(data).unwrap());
                }
            }
        }
    }
    events
}

#[tokio::test]
async fn events_replay_history_then_follow_live() {
    let t = TestHub::start().await;
    let alice: Agent = t.create("alice").await.json().await.unwrap();

    let resp = t.get("/v1/events?since=0").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // Deleting stops the session first, which says what it now does with messages
    //, then removes it.
    let reader = tokio::spawn(read_events(resp, 4));

    // Give the stream time to replay history before producing a live event.
    tokio::time::sleep(Duration::from_millis(100)).await;
    t.delete(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();

    let events = reader.await.unwrap();
    let types: Vec<_> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "hub.started",
            "agent.created",
            "agent.delivery_changed",
            "agent.removed"
        ]
    );
    let seqs: Vec<_> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));

    // Resuming after the first event skips it.
    let resumed = t
        .get("/v1/events")
        .header("Last-Event-ID", seqs[0].to_string())
        .send()
        .await
        .unwrap();
    let again = read_events(resumed, 2).await;
    assert_eq!(again[0]["seq"].as_u64().unwrap(), seqs[1]);
}

#[tokio::test]
async fn second_hub_on_same_home_fails() {
    let t = TestHub::start().await;
    let second = crossagents_hub::start(HubConfig::new(t.paths.clone(), 0)).await;
    let err = second.err().expect("second hub must not start");
    assert!(err.to_string().contains("already running"), "{err}");
}

#[tokio::test]
async fn shutdown_over_api_stops_hub_and_removes_hub_file() {
    let t = TestHub::start().await;
    assert!(t.paths.hub_file().exists());
    // An open event stream must not block shutdown.
    let _stream = t.get("/v1/events").send().await.unwrap();

    let resp = t.post("/v1/shutdown").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    tokio::time::timeout(Duration::from_secs(5), t.hub.wait())
        .await
        .expect("hub did not stop")
        .unwrap();
    assert!(!t.paths.hub_file().exists());
}

#[tokio::test]
async fn solo_chat_cannot_enter_team_protocol() {
    let t = TestHub::start().await;
    let response = t.create("solo-boundary").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let agent: Agent = response.json().await.unwrap();
    let request = json!({"planner": agent.id, "request": "team boundary", "auto_approve": false});
    let response = t.post("/v1/runs").json(&request).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let response = t.post("/v1/works").json(&request).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let token = t.hub.issue_agent_token(agent.id).await;
    let response = t.client.get(t.url("/v1/me/tools"))
        .bearer_auth(token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}


#[tokio::test]
async fn explicit_team_work_rejects_solo_and_foreign_members() {
    let t = TestHub::start().await;
    let lead: Agent = t.create_team("team-lead").await.json().await.unwrap();
    let mate: Agent = t.create_team("team-mate").await.json().await.unwrap();
    let solo: Agent = t.create("solo-mate").await.json().await.unwrap();
    let request = json!({"planner": lead.id, "request": "team boundary", "team": [mate.id]});
    let wrong = t.post("/v1/works")
        .json(&json!({"planner": lead.id, "request": "team boundary", "team": [solo.id]}))
        .send().await.unwrap();
    assert_eq!(wrong.status(), StatusCode::CONFLICT);
    let response = t.post("/v1/works").json(&request).send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run: crossagents_core::Run = serde_json::from_str(&body).unwrap();
    let work = run.work_id.expect("first round has a work group");
    let store = t.hub.bus.store();
    assert_eq!(store.team_work(lead.id).await.unwrap(), Some(work));
    assert_eq!(store.team_work(mate.id).await.unwrap(), Some(work));
    assert_eq!(store.team_work(solo.id).await.unwrap(), None);
    assert_eq!(store.session_domain(solo.id).await.unwrap(), crossagents_core::SessionDomain::Solo);
    let token = t.hub.issue_agent_token(lead.id).await;
    let response = t.client.get(t.url("/v1/me/tools")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let tools: Value = response.json().await.unwrap();
    assert!(tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "whoami"));
    assert!(!tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "work_start"));
    let response = t.client.post(t.url("/v1/me/tools/agent_get")).bearer_auth(&token)
        .json(&json!({"name": solo.id})).send().await.unwrap();
    assert!(!response.status().is_success());
    let another: Agent = t.create_team("other-lead").await.json().await.unwrap();
    let response = t.post("/v1/works")
        .json(&json!({"planner": another.id, "request": "new group", "team": [mate.id]}))
        .send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let second_work = crossagents_core::Work {
        id: crossagents_core::WorkId::new(), title: "Independent group".into(),
        repo: another.cwd.clone(), lead: another.id, team: vec![],
        created_at: chrono::Utc::now(), updated_at: chrono::Utc::now(), archived_at: None,
    };
    store.insert_work(&second_work).await.unwrap();
    let second_token = t.hub.issue_agent_token(another.id).await;
    let note_url = t.url("/v1/me/tools/note_write");
    t.client.post(&note_url).bearer_auth(&token).json(&json!({"scope":"team","key":"decision","text":"first"}))
        .send().await.unwrap().error_for_status().unwrap();
    let response = t.client.post(t.url("/v1/me/tools/note_read")).bearer_auth(&second_token)
        .json(&json!({"scope":"team","key":"decision"})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    t.client.post(&note_url).bearer_auth(&second_token).json(&json!({"scope":"team","key":"decision","text":"second"}))
        .send().await.unwrap().error_for_status().unwrap();
    let notes: Value = t.get("/v1/notes?scope=team").send().await.unwrap().json().await.unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().len(), 2);
    let roster: Value = t.get("/v1/agents").send().await.unwrap().json().await.unwrap();
    let solo_entry = roster["agents"].as_array().unwrap().iter().find(|entry| entry["id"] == json!(solo.id)).unwrap();
    assert_eq!(solo_entry["session_domain"], "solo");
    assert_eq!(solo_entry["team_work_id"], Value::Null);

    let task = crossagents_core::TaskId::new();
    let claim = crossagents_core::AgentClaim::new(mate.id, run.id, Some(task), crossagents_core::ClaimRole::Worker, false);
    store.claim_agent(&claim).await.unwrap();
    let task_token = t.hub.issue_agent_token(mate.id).await;
    assert_eq!(t.client.get(t.url("/v1/me/tools")).bearer_auth(&task_token).send().await.unwrap().status(), StatusCode::OK);
    store.release_agent(mate.id, run.id).await.unwrap();
    assert_eq!(t.client.get(t.url("/v1/me/tools")).bearer_auth(&task_token).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    t.post(&format!("/v1/works/{work}/archive")).json(&json!({"archived":true}))
        .send().await.unwrap().error_for_status().unwrap();
    let response = t.client.get(t.url("/v1/me/tools")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
