//! The MCP tool entry (`POST /v1/me/tools/{name}`) resolves a teammate by name
//! or id inside the caller's workspace, and refuses anyone outside it.

use std::path::Path;

use crossagents_hub::{HubConfig, Paths, RunningHub};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;

struct TestHub {
    hub: RunningHub,
    client: Client,
    base: String,
    home: TempDir,
}

impl TestHub {
    async fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::new(home.path());
        let mut config = HubConfig::new(paths, 0);
        config.plugins.insert(
            "claude".into(),
            crossagents_plugins::PluginConfig {
                native_command: vec!["crossagents-test-no-such-cli".into()],
                ..Default::default()
            },
        );
        let hub = crossagents_hub::start(config).await.unwrap();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client: Client::new(),
            base,
            home,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn create(&self, name: &str, cwd: &Path) -> crossagents_core::Agent {
        let resp = self
            .client
            .post(self.url("/v1/team-agents"))
            .bearer_auth(&self.hub.token)
            .json(&json!({
                "name": name,
                "plugin": "claude",
                "model": "haiku",
                "cwd": cwd.display().to_string()
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "{}",
            resp.text().await.unwrap()
        );
        resp.json().await.unwrap()
    }

    async fn call(&self, token: &str, tool: &str, input: Value) -> reqwest::Response {
        self.client
            .post(self.url(&format!("/v1/me/tools/{tool}")))
            .bearer_auth(token)
            .json(&input)
            .send()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn mcp_tools_resolve_a_workspace_name_and_refuse_another_workspace() {
    let t = TestHub::start().await;
    let here = t.home.path().join("workspace");
    let there = t.home.path().join("other");
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(&there).unwrap();

    let alice = t.create("Alice", &here).await;
    let bob = t.create("Bob", &here).await;
    let zed = t.create("Zed", &there).await;
    t.hub.bus.store().insert_work(&crossagents_core::Work {
        id: crossagents_core::WorkId::new(), title: "Group".into(), repo: here.clone(),
        lead: alice.id, team: vec![bob.id], team_permission: None, created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(), archived_at: None,
    }).await.unwrap();
    let token = t.hub.issue_agent_token(alice.id).await;

    let detail = t.call(&token, "agent_get", json!({ "name": "bob" })).await;
    assert_eq!(
        detail.status(),
        StatusCode::OK,
        "{}",
        detail.text().await.unwrap()
    );
    let detail: Value = t
        .call(&token, "agent_get", json!({ "name": "Bob" }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(detail["name"], "Bob", "{detail}");

    let sent = t
        .call(
            &token,
            "agent_send",
            json!({ "to": "Bob", "text": "ping by name" }),
        )
        .await;
    assert_eq!(
        sent.status(),
        StatusCode::OK,
        "{}",
        sent.text().await.unwrap()
    );
    let sent: Value = t
        .call(
            &token,
            "agent_send",
            json!({ "to": bob.id, "text": "ping by id" }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(sent["messages"][0]["to"], bob.id.to_string(), "{sent}");

    let read = t
        .call(&token, "session_read", json!({ "agent": "Bob" }))
        .await;
    assert_eq!(
        read.status(),
        StatusCode::OK,
        "{}",
        read.text().await.unwrap()
    );
    let read: Value = t
        .call(&token, "session_read", json!({ "agent": "bob" }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(read["agent_id"], json!(bob.id), "{read}");
    assert_eq!(read["agent_name"], "Bob", "{read}");

    let found = t
        .call(
            &token,
            "session_search",
            json!({ "query": "ping", "agent": "Bob" }),
        )
        .await;
    assert_eq!(
        found.status(),
        StatusCode::OK,
        "{}",
        found.text().await.unwrap()
    );

    let watch = t
        .call(&token, "watch", json!({ "agent": "Bob", "on": ["done"] }))
        .await;
    assert_eq!(
        watch.status(),
        StatusCode::OK,
        "{}",
        watch.text().await.unwrap()
    );

    for (tool, input) in [
        ("agent_send", json!({ "to": "Zed", "text": "no" })),
        ("agent_send", json!({ "to": zed.id, "text": "no" })),
        ("agent_get", json!({ "name": "Zed" })),
        ("session_read", json!({ "agent": "Zed" })),
        ("session_read", json!({ "agent": zed.id })),
        ("session_search", json!({ "query": "ping", "agent": "Zed" })),
        ("watch", json!({ "agent": zed.id })),
    ] {
        let resp = t.call(&token, tool, input).await;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(status, StatusCode::CONFLICT, "{tool}: {body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("not in your work group"),
            "{tool}: {body}"
        );
    }
}

#[tokio::test]
async fn mcp_plan_submission_resolves_names_to_stored_ids() {
    let t = TestHub::start().await;
    let here = t.home.path().join("workspace");
    std::fs::create_dir_all(&here).unwrap();
    let lead = t.create("Alice", &here).await;
    let worker = t.create("Bob", &here).await;
    let reviewer = t.create("Ivy", &here).await;
    let outsider = t.create("Zed", &here).await;
    let created = t.client.post(t.url("/v1/works"))
        .bearer_auth(&t.hub.token)
        .json(&json!({"request": "write a plan", "planner": lead.id, "worker": worker.id, "reviewer": reviewer.id, "fresh": false}))
        .send().await.unwrap();
    assert_eq!(
        created.status(),
        StatusCode::CREATED,
        "{}",
        created.text().await.unwrap()
    );
    let run: crossagents_core::Run = created.json().await.unwrap();
    let token = t.hub.issue_agent_token(run.planner).await;
    let bad = t.call(&token, "plan_submit", json!({"tasks": [{"key": "a", "title": "a", "assignee": outsider.id, "spec": {"goal": "a"}}]})).await;
    assert_eq!(
        bad.status(),
        StatusCode::CONFLICT,
        "{}",
        bad.text().await.unwrap()
    );
    let submitted = t.call(&token, "plan_submit", json!({"tasks": [{"key": "a", "title": "a", "assignee": "bob", "reviewer": "Ivy", "spec": {"goal": "a"}}]})).await;
    assert_eq!(
        submitted.status(),
        StatusCode::OK,
        "{}",
        submitted.text().await.unwrap()
    );
    let stored: Value = t
        .client
        .get(t.url(&format!("/v1/runs/{}", run.id)))
        .bearer_auth(&t.hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        stored["run"]["plan"][0]["assignee"],
        json!(worker.id),
        "{stored}"
    );
    assert_eq!(
        stored["run"]["plan"][0]["reviewer"],
        json!(reviewer.id),
        "{stored}"
    );
}
