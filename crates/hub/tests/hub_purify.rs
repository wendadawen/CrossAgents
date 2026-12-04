//! End-to-end tests for HubInfo.summary SSOT, POST /v1/hub/name, GET /v1/dirs,
//! obsolete /v1/nodes removal, and immediate SSE device.revoked delivery + EOF.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use chrono::Utc;
use crossagents_api_types::{
    CreateDeviceResponse, Event, EventKind, HubActivitySummary, HubInfo, ListDirsResponse,
};
use crossagents_core::human::ApprovalRecord;
use crossagents_core::tool_lifecycle::{
    ApprovalCancellationReason, ApprovalDenialReason, ApprovalKey, ApprovalReceipt,
    ApprovalRequestId, ApprovalResolution, SessionInstanceId,
};
use crossagents_core::{
    Agent, AgentId, AgentStatus, HumanAction, HumanItem, HumanItemKind, HumanItemStatus,
    NameSource, PermissionRequest, Run, RunConfig, RunId, RunMode, RunPolicy, RunStatus, Store,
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
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::json!({}),
        status,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: archived.then_some(now),
    }
}

fn make_run(worker: AgentId, status: RunStatus, repo: &Path, branch: &str) -> Run {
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
        repo: repo.to_path_buf(),
        base_branch: "main".into(),
        branch: branch.into(),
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
        checks_expected: None,
        delivery: None,
        pending_since: None,
        created_at: now,
        updated_at: now,
    }
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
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

    // Landing waits are projected from the actual Git branch comparison. A
    // completed run alone is insufficient evidence of work waiting to land.
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["commit", "--allow-empty", "-m", "base"]);
    git(repo.path(), &["checkout", "-b", "ca/test"]);
    std::fs::write(repo.path().join("change.txt"), "pending work\n").unwrap();
    git(repo.path(), &["add", "change.txt"]);
    git(repo.path(), &["commit", "-m", "change"]);
    git(repo.path(), &["checkout", "main"]);

    let awaiting_run = make_run(agent.id, RunStatus::AwaitingApproval, repo.path(), "ca/awaiting");
    let paused_run = make_run(agent.id, RunStatus::Paused, repo.path(), "ca/paused");
    let missing_branch = make_run(agent.id, RunStatus::Completed, repo.path(), "ca/missing");
    store.insert_run(&awaiting_run).await.unwrap();
    store.insert_run(&paused_run).await.unwrap();
    store.insert_run(&missing_branch).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 2);

    let unlanded_run = make_run(agent.id, RunStatus::Completed, repo.path(), "ca/test");
    store.insert_run(&unlanded_run).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    // A historical card with no approval owner or receipt is not a waiting
    // decision. The run's independent plan approval still counts.
    let approval = HumanItem {
        id: "approval-1".into(),
        kind: HumanItemKind::Question,
        from: agent.id,
        run_id: Some(awaiting_run.id),
        task_id: None,
        text: "Approve plan?".into(),
        detail: None,
        options: vec!["允许".into(), "拒绝".into()],
        default: Some("拒绝".into()),
        timeout_at: Some(Utc::now() + chrono::Duration::minutes(1)),
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: Some(HumanAction::Approval),
        created_at: Utc::now(),
    };
    store.put_human_item(&approval).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    let unowned = HumanItem {
        id: "unowned-approval".into(),
        run_id: None,
        ..approval
    };
    store.put_human_item(&unowned).await.unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    let lost_owner = HumanItem {
        id: "lost-owner-approval".into(),
        ..unowned
    };
    let lost_key = ApprovalKey {
        agent_id: agent.id,
        session_instance_id: SessionInstanceId::new(),
        message_id: None,
        request_id: ApprovalRequestId::new(),
    };
    store
        .insert_approval(
            &ApprovalRecord {
                receipt: ApprovalReceipt::new(lost_key),
                card_id: Some(lost_owner.id.clone()),
                deadline: lost_owner.timeout_at,
                kind: "command".into(),
                title: "fixture command".into(),
                vendor_request: None,
            },
            Some(&lost_owner),
        )
        .await
        .unwrap();
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 3);

    // Exercise the real approval owner's registration and durable insertion, then
    // settle the same receipt through the public HTTP answer route.
    let key = ApprovalKey {
        agent_id: agent.id,
        session_instance_id: SessionInstanceId::new(),
        message_id: None,
        request_id: ApprovalRequestId::new(),
    };
    let (_cancel, cancellation) = tokio::sync::watch::channel(ApprovalCancellationReason::Vendor);
    let orchestrator = t.hub.orchestrator.clone();
    let approval_agent = agent.clone();
    let approval_key = key.clone();
    let decision = tokio::spawn(async move {
        orchestrator
            .decide_approval(
                &approval_agent,
                &approval_key,
                &PermissionRequest {
                    id: "fixture-request".into(),
                    turn_id: None,
                    kind: "command".into(),
                    title: "fixture command".into(),
                    command: None,
                },
                cancellation,
            )
            .await
    });
    let record = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(record) = store.get_approval(&key).await.unwrap() {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("approval owner did not persist its receipt");
    assert!(record.receipt.resolution().is_none());
    let card = store
        .get_human_item(record.card_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(card.status, HumanItemStatus::Open);
    assert_eq!(t.info().await.summary.unwrap().waiting_count, 4);

    t.request(
        Method::POST,
        &format!("/v1/questions/{}/answer", card.id),
        &t.hub.token,
    )
    .json(&json!({"answer": card.options.last().unwrap()}))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    let denied = ApprovalResolution::Denied {
        reason: ApprovalDenialReason::Human,
    };
    assert_eq!(decision.await.unwrap(), denied);
    assert_eq!(
        store.get_approval(&key).await.unwrap().unwrap().receipt.resolution(),
        Some(denied)
    );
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

    // Control characters are rejected with the current Hub terminology.
    let bad = t
        .request(Method::POST, "/v1/hub/name", &t.hub.token)
        .json(&json!({ "name": "bad\nname" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let body = bad.text().await.unwrap();
    assert!(body.contains("Hub 名称不能包含控制字符"), "{body}");
    assert!(!body.contains("主机"), "{body}");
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
        .json(&json!({ "name": "iphone-sse", "level": "read" }))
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
        .json(&json!({ "name": "ipad-bystander", "level": "read" }))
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
