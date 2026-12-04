//! Real process and MCP boundaries between standalone chats and work groups.

mod common;

use common::{TestHub, call, git_repo};
use crossagents_core::{EventKind, SessionDomain};
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};
use serde_json::{Value, json};

#[tokio::test]
async fn solo_process_has_browser_only_mcp_and_cannot_create_team() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let solo = t.add_agent_in("solo", Some("haiku"), repo.path()).await;
    let mut w = t.watch().await;
    t.send(solo.id, "[call browser_tabs {}] [call whoami {}]").await;
    w.turn_completed().await;
    assert!(w.output().contains("需要打开 CrossAgents 窗口"), "{}", w.output());
    assert!(w.output().contains("whoami is not available"), "{}", w.output());
    assert_eq!(t.hub.bus.store().session_domain(solo.id).await.unwrap(), SessionDomain::Solo);
    let response = t.post("/v1/works", json!({"planner":solo.id,"request":"separate team"})).await;
    assert_eq!(response.status(), 409);
    let works: Value = t.get("/v1/works").await.json().await.unwrap();
    assert!(works["works"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn solo_process_browser_round_trip_through_a_browser_host() {
    let t = TestHub::start().await;
    let solo = t.add_agent("solo-browser", None).await;
    let _browser_host = t.get("/v1/events?live=true&browser=true").await;
    let mut w = t.watch().await;
    t.send(solo.id, "[call browser_tabs {}]").await;
    let request = w.until("browser request from solo", |event| matches!(&event.kind,
        EventKind::BrowserRequest { agent, tool, .. } if agent.id == solo.id && tool == "browser_tabs")).await;
    let EventKind::BrowserRequest { id, .. } = request.kind else { unreachable!() };
    let response = t.post(&format!("/v1/browser/requests/{id}/claim"), json!({})).await;
    assert!(response.status().is_success());
    let response = t.post(&format!("/v1/browser/requests/{id}/result"), json!({"ok":true,"output":[]})).await;
    assert!(response.status().is_success());
    w.until("successful browser tool", |e| matches!(&e.kind, EventKind::AgentMcpExecution { key, tool, lifecycle: ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { .. } } }
        if key.request.agent_id == solo.id && key.request.session_instance_id.is_some() && tool == "browser_tabs")).await;
    w.turn_completed().await;
    assert!(w.output().contains("called browser_tabs"), "{}", w.output());
    let tokens: Value = serde_json::from_slice(&std::fs::read(t.paths.home.join("agent-tokens.json")).unwrap()).unwrap();
    let token = tokens.as_object().unwrap().iter()
        .find(|(_, identity)| identity["agent"] == json!(solo.id))
        .map(|(token, _)| token.clone()).expect("solo browser credential");
    let response = t.post(&format!("/v1/agents/{}/stop", solo.id), json!({})).await;
    assert!(response.status().is_success());
    let response = t.client.get(format!("{}/v1/me/tools", t.base)).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn explicit_team_process_has_scoped_mcp_and_first_round() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let lead = t.add_team_agent_in("team-lead", Some("haiku"), repo.path()).await;
    let solo = t.add_agent_in("solo", Some("haiku"), repo.path()).await;
    let mut w = t.watch().await;
    let response = t.post("/v1/works", json!({
        "planner": lead.id,
        "request": format!("Own work. {}", call("whoami", json!({})))
    })).await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
    let run: crossagents_core::Run = response.json().await.unwrap();
    let work = run.work_id.unwrap();
    assert_eq!(run.planner, lead.id);
    w.until("collaboration tool", |e| matches!(&e.kind, EventKind::AgentMcpExecution { key, tool, lifecycle: ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { .. } } } if key.request.agent_id == lead.id && key.request.session_instance_id.is_some() && tool == "whoami")).await;
    w.turn_completed().await;
    assert!(w.output().contains("whoami"));
    assert_eq!(t.hub.bus.store().team_work(lead.id).await.unwrap(), Some(work));
    assert_eq!(t.hub.bus.store().team_work(solo.id).await.unwrap(), None);
    let tokens: Value = serde_json::from_slice(&std::fs::read(t.paths.home.join("agent-tokens.json")).unwrap()).unwrap();
    let token = tokens.as_object().unwrap().iter()
        .find(|(_, identity)| identity["agent"] == json!(lead.id))
        .map(|(token, _)| token.clone()).expect("team session credential");
    let response = t.client.get(format!("{}/v1/me/tools", t.base)).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let tools: Value = response.json().await.unwrap();
    assert!(!tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "work_start"));
    let response = t.post(&format!("/v1/agents/{}/stop", lead.id), json!({})).await;
    assert!(response.status().is_success());
    let response = t.client.get(format!("{}/v1/me/tools", t.base)).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), 401);
    let transcript: Value = t.get(&format!("/v1/agents/{}/transcript", lead.id)).await.json().await.unwrap();
    assert!(!transcript["entries"].as_array().unwrap().is_empty());
}


#[tokio::test]
async fn removing_a_team_round_keeps_the_independent_solo_history() {
    let t = TestHub::start().await;
    let solo = t.add_agent("solo", None).await;
    let lead = t.add_team_agent("lead", None).await;
    let mut events = t.watch().await;
    t.send(solo.id, "independent-history").await;
    events.turn_completed().await;
    let response = t.post("/v1/works", json!({"planner":lead.id,"request":"team work"})).await;
    assert_eq!(response.status(), 201);
    let run: crossagents_core::Run = response.json().await.unwrap();
    assert_eq!(run.origin_chat_id, None);
    assert_eq!(run.planner, lead.id);
    let response = t.post(&format!("/v1/runs/{}/cancel", run.id), json!({})).await;
    assert!(response.status().is_success());
    let response = t.delete(&format!("/v1/runs/{}", run.id)).await;
    assert!(response.status().is_success());
    let work = run.work_id.unwrap();
    let response = t.post(&format!("/v1/works/{work}/rounds"), json!({"request":"another round"})).await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
    let next: crossagents_core::Run = response.json().await.unwrap();
    assert_eq!(next.work_id, Some(work));
    assert_eq!(next.planner, lead.id);
    let transcript: Value = t.get(&format!("/v1/agents/{}/transcript", solo.id)).await.json().await.unwrap();
    assert!(transcript.to_string().contains("independent-history"));
    assert_eq!(t.hub.bus.store().session_domain(solo.id).await.unwrap(), SessionDomain::Solo);
}

#[tokio::test]
async fn staged_team_session_is_not_another_kind_of_solo_chat() {
    let t = TestHub::start().await;
    let staged = t.add_team_agent("staged", None).await;
    let solo = t.add_agent("solo", None).await;
    let response = t.post("/v1/works", json!({"planner":staged.id,"team":[solo.id],"request":"team work"})).await;
    assert_eq!(response.status(), 409);
    assert_eq!(t.hub.bus.store().team_work(staged.id).await.unwrap(), None);
    assert_eq!(t.hub.bus.store().team_work(solo.id).await.unwrap(), None);
    assert_eq!(t.hub.bus.store().session_domain(staged.id).await.unwrap(), SessionDomain::Team);
}
