//! End-to-end tests for HubInfo.summary SSOT, POST /v1/hub/name, GET /v1/dirs,
//! obsolete /v1/nodes removal, and immediate SSE device.revoked delivery + EOF.

use std::path::PathBuf;
use std::time::Duration;

use chrono::Utc;
use crossagents_api_types::{
    CreateDeviceResponse, Event, EventKind, HubActivitySummary, HubInfo, ListDirsResponse,
};
use crossagents_core::{
    Agent, AgentId, AgentProfile, AgentStatus, HumanAction, HumanItem, HumanItemKind,
    HumanItemStatus, NameSource, Role, Run, RunConfig, RunId, RunMode, RunPolicy, RunStatus,
    Store,
};
use crossagents_hub::{HubConfig, Paths, RunningHub};
use crossagents_store_sqlite::SqliteStore;
use futures::StreamExt;
use reqwest::{Client, Method, StatusCode};
use serde_json::json;

struct TestHub {
    hub: RunningHub,
    client: Client,
    base: String,
    paths: Paths,
    _home: tempfile::TempDir,
}

impl TestHub {
    async fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::new(home.path());
        let config = HubConfig::new(paths.clone(), 0);
        let hub = crossagents_hub::start(config).await.unwrap();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client: Client::builder().no_proxy().build().unwrap(),
            base,
            paths,
            _home: home,
        }
    }

    fn request(&self, method: Method, path: &str, token: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token)
    }

    async fn info(&self) -> HubInfo {
        self.request(Method::GET, "/v1/info", &self.hub.token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn finish(self) {
        self.hub.shutdown();
        self.hub.wait().await.unwrap();
    }
}

fn make_agent(name: &str, status: AgentStatus, archived: bool) -> Agent {
    let now = Utc::now();
    Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: NameSource::Chosen,
        plugin: "claude".into(),
        driver: None,
        model: None,
        role: Role::Worker,
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({}),
        status,
        created_at: now,
        updated_at: now,
        profile: AgentProfile::default(),
        topic: None,
        archived_at: archived.then_some(now),
        node: None,
    }
}

fn make_run(worker: AgentId, status: RunStatus) -> Run {
    let now = Utc::now();
    Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        id: RunId::new(),
        title: "test run".into(),
        request: "do work".into(),
        planner: worker,
        status,
        config: RunConfig {
            worker,
            reviewer: None,
            auto_approve: false,
            max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
            team: vec![worker],
            policy: RunPolicy::default(),
        },
        repo: PathBuf::from("."),
        base_branch: "main".into(),
        branch: "ca/test".into(),
        in_place: false,
        mode: RunMode::worktree(),
        note: None,
        plan: Vec::new(),
        lead_note: None,
        landed: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn info_summary_reflects_sqlite_store_state() {
    let t = TestHub::start().await;
    assert_eq!(
        t.info().await.summary,
        Some(HubActivitySummary {
            waiting_count: 0,
            running_count: 0,
        })
    );

    let store = SqliteStore::open(&t.paths.db()).await.unwrap();
    let agent = make_agent("alpha", AgentStatus::Running, false);
    let archived_agent = make_agent("beta", AgentStatus::Running, true);
    store.insert_agent(&agent).await.unwrap();
    store.insert_agent(&archived_agent).await.unwrap();

    // Inserting an open notice MUST yield waiting_count == 0.
    let notice = HumanItem {
        id: "notice-1".into(),
        kind: HumanItemKind::Notice,
        from: agent.id,
        run_id: None,
        task_id: None,
        text: "FYI".into(),
        detail: None,
        options: Vec::new(),
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    };
    store.put_human_item(&notice).await.unwrap();
    assert_eq!(
        t.info().await.summary,
        Some(HubActivitySummary {
            waiting_count: 0,
            running_count: 1,
        })
    );

    // Inserting an open question MUST yield waiting_count == 1.
    let question = HumanItem {
        id: "q-1".into(),
        kind: HumanItemKind::Question,
        from: agent.id,
        run_id: None,
        task_id: None,
        text: "Proceed?".into(),
        detail: None,
        options: vec!["Yes".into(), "No".into()],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    };
    store.put_human_item(&question).await.unwrap();
    assert_eq!(
        t.info().await.summary,
        Some(HubActivitySummary {
            waiting_count: 1,
            running_count: 1,
        })
    );

    // AwaitingApproval run + matching Approval item deduplicates, Paused run ignored,
    // Completed unlanded run counted.
    let awaiting_run = make_run(agent.id, RunStatus::AwaitingApproval);
    let paused_run = make_run(agent.id, RunStatus::Paused);
    let unlanded_run = make_run(agent.id, RunStatus::Completed);
    store.insert_run(&awaiting_run).await.unwrap();
    store.insert_run(&paused_run).await.unwrap();
    store.insert_run(&unlanded_run).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    let approval = HumanItem {
        id: "approval-1".into(),
        kind: HumanItemKind::Question,
        from: agent.id,
        run_id: Some(awaiting_run.id),
        task_id: None,
        text: "Approve plan?".into(),
        detail: None,
        options: vec!["Approve".into()],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: Some(HumanAction::Approval),
        created_at: Utc::now(),
    };
    store.put_human_item(&approval).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    store.close().await;
    t.finish().await;
}

#[tokio::test]
async fn set_hub_name_updates_info_hostname_immediately() {
    let t = TestHub::start().await;

    let updated: HubInfo = t
        .request(Method::POST, "/v1/hub/name", &t.hub.token)
        .json(&json!({ "name": "studio-mac" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        updated.machine.as_ref().map(|m| m.hostname.as_str()),
        Some("studio-mac")
    );
    assert!(updated.summary.is_some());

    let fetched = t.info().await;
    assert_eq!(
        fetched.machine.as_ref().map(|m| m.hostname.as_str()),
        Some("studio-mac")
    );

    // Control characters are rejected with purified copy ("主机", not "中心").
    let bad = t
        .request(Method::POST, "/v1/hub/name", &t.hub.token)
        .json(&json!({ "name": "bad\nname" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let body = bad.text().await.unwrap();
    assert!(body.contains("主机"), "{body}");
    assert!(!body.contains("中心"), "{body}");

    t.finish().await;
}

#[tokio::test]
async fn list_dirs_browses_tempdir_and_obsolete_nodes_route_is_gone() {
    let t = TestHub::start().await;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("beta")).unwrap();
    std::fs::create_dir(root.path().join("Alpha")).unwrap();
    std::fs::create_dir(root.path().join(".hidden")).unwrap();
    std::fs::write(root.path().join("plain.txt"), "hello").unwrap();

    let resp: ListDirsResponse = t
        .request(
            Method::GET,
            &format!("/v1/dirs?path={}", root.path().to_string_lossy()),
            &t.hub.read_token,
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp.os, std::env::consts::OS);
    assert_eq!(resp.path, root.path().to_string_lossy());
    assert!(resp.parent.is_some());
    assert!(!resp.truncated);
    let names: Vec<&str> = resp.dirs.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["Alpha", "beta", ".hidden"]);

    // Obsolete subordinate-node routes must no longer exist.
    let old_nodes = t
        .request(Method::GET, "/v1/nodes", &t.hub.read_token)
        .send()
        .await
        .unwrap();
    assert_eq!(old_nodes.status(), StatusCode::NOT_FOUND);

    t.finish().await;
}

#[tokio::test]
async fn sse_revocation_delivers_device_revoked_then_closes_and_rejects_with_401() {
    let t = TestHub::start().await;

    let victim: CreateDeviceResponse = t
        .request(Method::POST, "/v1/devices", &t.hub.token)
        .json(&json!({ "name": "iphone-sse", "kind": "client", "level": "read" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let bystander: CreateDeviceResponse = t
        .request(Method::POST, "/v1/devices", &t.hub.token)
        .json(&json!({ "name": "ipad-bystander", "kind": "client", "level": "read" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let victim_sse = t
        .request(Method::GET, "/v1/events?live=true", &victim.token)
        .send()
        .await
        .unwrap();
    assert_eq!(victim_sse.status(), StatusCode::OK);

    let bystander_sse = t
        .request(Method::GET, "/v1/events?live=true", &bystander.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bystander_sse.status(), StatusCode::OK);

    // Revoke the victim device.
    let revoke_resp = t
        .request(
            Method::DELETE,
            &format!("/v1/devices/{}", victim.device.id),
            &t.hub.token,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::OK);

    // Victim's open SSE stream MUST receive `device.revoked` AND immediately terminate (EOF).
    let mut raw = Vec::new();
    let mut stream = victim_sse.bytes_stream();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(chunk) = stream.next().await {
            raw.extend_from_slice(&chunk.unwrap());
        }
    })
    .await
    .expect("revoked device SSE stream did not reach EOF");

    let text = String::from_utf8(raw).unwrap();
    assert!(
        text.contains("event: device.revoked"),
        "missing event: device.revoked in SSE payload: {text}"
    );
    let parsed_events: Vec<Event> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Event>(data.trim_start()).ok())
        .collect();
    assert!(
        parsed_events.iter().any(|ev| matches!(
            &ev.kind,
            EventKind::DeviceRevoked { device } if device.id == victim.device.id
        )),
        "parsed SSE events did not contain DeviceRevoked for victim: {parsed_events:?}"
    );

    // Subsequent GET /v1/info with revoked token MUST return 401 Unauthorized.
    let info_after = t
        .request(Method::GET, "/v1/info", &victim.token)
        .send()
        .await
        .unwrap();
    assert_eq!(info_after.status(), StatusCode::UNAUTHORIZED);

    // Bystander stream must remain open.
    let mut bystander_stream = bystander_sse.bytes_stream();
    let ended = tokio::time::timeout(Duration::from_millis(150), async {
        while bystander_stream.next().await.is_some() {}
    })
    .await;
    assert!(ended.is_err(), "bystander SSE stream unexpectedly closed");
    drop(bystander_stream);

    t.finish().await;
}
