use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Hub;

use super::{
    Remote,
    pool::{PollError, extract_info_machine, poll_hub_stats},
    state::{HostRuntime, HostStats},
    store::{clean_host_name, loopback},
    tunnel::parse_link_path_event,
    types::{HubInfoPayload, Link, Pairing, Route, Target, Tunnel},
};

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tauri::async_runtime::block_on(future)
}

fn sample_pairing(device_id: &str, host: &str, endpoint: &str) -> Pairing {
    Pairing {
        target: Target {
            host: host.to_owned(),
        },
        route: Route::Link {
            link: Link {
                endpoint: endpoint.to_owned(),
                relay: None,
                custom_relay: false,
                addrs: Vec::new(),
            },
        },
        device_name: "laptop".to_owned(),
        device_id: device_id.to_owned(),
        paired_at: "2026-12-01T00:00:00Z".to_owned(),
    }
}

fn attach_connected_runtime(
    remote: &Remote,
    host_id: &str,
    port: u16,
    token: &str,
    generation: u64,
) {
    let mut state = remote.state.lock().expect("remote state");
    state.hosts.insert(
        host_id.to_owned(),
        HostRuntime {
            tunnel: Tunnel {
                status: "connected",
                local_port: Some(port),
                reason: None,
                stopped: false,
                path: Some("direct"),
            },
            token: Some(token.to_owned()),
            stats: HostStats::default(),
            generation,
            worker: None,
        },
    );
}

#[derive(Clone)]
struct FakeHubState {
    token: String,
    os: String,
    hostname: Arc<Mutex<String>>,
    summary: Arc<Mutex<Option<(u32, u32)>>>,
    revoked: Arc<AtomicBool>,
    admin_allowed: Arc<AtomicBool>,
    info_hits: Arc<AtomicUsize>,
    rename_hits: Arc<AtomicUsize>,
    unexpected_hits: Arc<AtomicUsize>,
}

impl FakeHubState {
    fn new(token: &str, os: &str, hostname: &str, summary: Option<(u32, u32)>) -> Self {
        Self {
            token: token.to_owned(),
            os: os.to_owned(),
            hostname: Arc::new(Mutex::new(hostname.to_owned())),
            summary: Arc::new(Mutex::new(summary)),
            revoked: Arc::new(AtomicBool::new(false)),
            admin_allowed: Arc::new(AtomicBool::new(true)),
            info_hits: Arc::new(AtomicUsize::new(0)),
            rename_hits: Arc::new(AtomicUsize::new(0)),
            unexpected_hits: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        if self.revoked.load(Ordering::SeqCst) {
            return false;
        }
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            == Some(format!("Bearer {}", self.token).as_str())
    }

    fn info_json(&self) -> Value {
        let hostname = self.hostname.lock().expect("hostname").clone();
        let mut body = json!({
            "machine": { "os": self.os, "hostname": hostname }
        });
        if let Some((waiting, running)) = *self.summary.lock().expect("summary") {
            body["summary"] = json!({
                "waiting_count": waiting,
                "running_count": running,
            });
        }
        body
    }
}

#[derive(Deserialize)]
struct RenameReq {
    name: String,
}

struct FakeHubServer {
    port: u16,
    state: FakeHubState,
    handle: tauri::async_runtime::JoinHandle<()>,
}

impl FakeHubServer {
    async fn start(state: FakeHubState) -> Self {
        async fn get_info(
            State(st): State<FakeHubState>,
            headers: HeaderMap,
        ) -> (StatusCode, Json<Value>) {
            st.info_hits.fetch_add(1, Ordering::SeqCst);
            if !st.authorized(&headers) {
                return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "revoked" })));
            }
            (StatusCode::OK, Json(st.info_json()))
        }

        async fn set_name(
            State(st): State<FakeHubState>,
            headers: HeaderMap,
            Json(req): Json<RenameReq>,
        ) -> (StatusCode, Json<Value>) {
            st.rename_hits.fetch_add(1, Ordering::SeqCst);
            if !st.authorized(&headers) {
                return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "revoked" })));
            }
            if !st.admin_allowed.load(Ordering::SeqCst) {
                return (StatusCode::FORBIDDEN, Json(json!({ "error": "forbidden" })));
            }
            *st.hostname.lock().expect("hostname") = req.name.trim().to_owned();
            (StatusCode::OK, Json(st.info_json()))
        }

        async fn unexpected(State(st): State<FakeHubState>) -> (StatusCode, Json<Value>) {
            st.unexpected_hits.fetch_add(1, Ordering::SeqCst);
            (StatusCode::NOT_FOUND, Json(json!({ "error": "unexpected" })))
        }

        let app = Router::new()
            .route("/v1/info", get(get_info))
            .route("/v1/hub/name", post(set_name))
            .fallback(unexpected)
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tauri::async_runtime::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { port, state, handle }
    }

    fn hub(&self, host_id: Option<&str>, generation: Option<u64>) -> Hub {
        Hub {
            base: loopback(self.port),
            token: self.state.token.clone(),
            remote_host_id: host_id.map(str::to_owned),
            remote_generation: generation,
        }
    }
}

impl Drop for FakeHubServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn test_client() -> Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().build().expect("test client")
}

#[test]
fn parses_link_connected_and_path_events() {
    assert_eq!(
        parse_link_path_event(r#"{"event":"connected","direct":true}"#),
        Some("direct")
    );
    assert_eq!(
        parse_link_path_event(r#"{"event":"connected","direct":false}"#),
        Some("relay")
    );
    assert_eq!(
        parse_link_path_event(r#"{"event":"path","direct":true}"#),
        Some("direct")
    );
    assert_eq!(
        parse_link_path_event(r#"{"event":"listening","port":12345}"#),
        None
    );
    assert_eq!(parse_link_path_event("not json"), None);
}

#[test]
fn cleans_host_names_and_prefers_alias() {
    assert_eq!(clean_host_name(None, "mac-studio.local"), "mac-studio");
    assert_eq!(clean_host_name(None, "mac-studio.LOCAL."), "mac-studio");
    assert_eq!(clean_host_name(None, "workstation.lan"), "workstation");
    assert_eq!(
        clean_host_name(None, "hub.corp.example.com"),
        "hub.corp.example.com"
    );
    assert_eq!(
        clean_host_name(Some("  家里主力  "), "mac-studio.local"),
        "家里主力"
    );
    assert_eq!(
        clean_host_name(Some("   "), "mac-studio.local"),
        "mac-studio"
    );
}

#[test]
fn loads_saves_and_normalizes_remote_v2_json() {
    let dir = tempfile::tempdir().unwrap();
    let remote = Remote::from_dir(dir.path());
    remote
        .upsert_host_state(sample_pairing("dev-1", "studio.local", "ep-1"))
        .unwrap();
    remote
        .upsert_host_state(sample_pairing("dev-2", "mini.lan", "ep-2"))
        .unwrap();
    remote.rename_host_state("local", "本机工作站").unwrap();
    remote.rename_host_state("dev-1", "家里主力").unwrap();
    remote.switch_host_state("dev-1").unwrap();
    assert!(dir.path().join("remote-v2.json").is_file());

    let reloaded = Remote::from_dir(dir.path());
    let conn = reloaded.status();
    assert!(conn.bundled_hub);
    assert_eq!(conn.active_host_id, "dev-1");
    assert_eq!(conn.hosts.len(), 3);
    assert_eq!(conn.hosts[0].id, "local");
    assert_eq!(conn.hosts[0].kind, "local");
    assert_eq!(conn.hosts[0].name, "本机工作站");
    assert_eq!(conn.hosts[1].id, "dev-1");
    assert_eq!(conn.hosts[1].name, "家里主力");
    assert_eq!(conn.hosts[1].raw_host, "studio.local");
    assert_eq!(conn.hosts[2].id, "dev-2");
    assert_eq!(conn.hosts[2].name, "mini");
    assert!(conn.revoked_notice.is_none());

    // Serialized Connection must expose ONLY pure Multi-Hub fields.
    let serialized = serde_json::to_value(&conn).unwrap();
    assert!(serialized.get("bundledHub").is_some());
    assert_eq!(serialized.get("activeHostId").and_then(Value::as_str), Some("dev-1"));
    assert!(serialized.get("hosts").is_some());
    assert!(serialized.get("defaultDeviceName").is_some());
    assert!(serialized.get("mode").is_none());
    assert!(serialized.get("remote").is_none());
    assert!(serialized.get("tunnel").is_none());
    assert!(serialized.get("shareNode").is_none());
    assert!(serialized.get("nodeStatus").is_none());
    assert!(serialized.get("revokedNotice").is_none());

    // Unknown active_host_id and blank aliases in remote-v2.json normalize cleanly.
    let dir_norm = tempfile::tempdir().unwrap();
    let v2_raw = json!({
        "active_host_id": "gone-host",
        "local_alias": "   ",
        "hosts": [{
            "id": "dev-9",
            "alias": "  ",
            "pairing": sample_pairing("dev-9", "box.local", "ep-9")
        }]
    });
    fs::write(
        dir_norm.path().join("remote-v2.json"),
        serde_json::to_vec(&v2_raw).unwrap(),
    )
    .unwrap();
    let normalized = Remote::from_dir(dir_norm.path()).status();
    assert_eq!(normalized.active_host_id, "local");
    assert_eq!(normalized.hosts.len(), 2);
    assert_eq!(normalized.hosts[0].alias, None);
    assert_eq!(normalized.hosts[1].alias, None);
    assert_eq!(normalized.hosts[1].name, "box");

    // Corrupt remote-v2.json falls back cleanly to local-only defaults.
    let dir_bad = tempfile::tempdir().unwrap();
    fs::write(dir_bad.path().join("remote-v2.json"), b"{not json").unwrap();
    let fallback = Remote::from_dir(dir_bad.path()).status();
    assert_eq!(fallback.active_host_id, "local");
    assert_eq!(fallback.hosts.len(), 1);
}

#[test]
fn manages_multiple_hosts_switch_rename_dedup_and_forget() {
    let dir = tempfile::tempdir().unwrap();
    let remote = Remote::from_dir(dir.path());
    let mut switch_rx = remote.subscribe_active_switch();

    let c0 = remote.status();
    assert_eq!(c0.active_host_id, "local");
    assert_eq!(c0.hosts.len(), 1);
    assert_eq!(c0.hosts[0].id, "local");
    assert!(!remote.is_remote());

    let (id1, changed1, replaced1) = remote
        .upsert_host_state(sample_pairing("dev-1", "mac1.local", "ep-1"))
        .unwrap();
    assert_eq!(id1, "dev-1");
    assert!(changed1);
    assert!(replaced1.is_empty());
    assert!(switch_rx.has_changed().unwrap());
    let _ = *switch_rx.borrow_and_update();

    let (id2, changed2, _) = remote
        .upsert_host_state(sample_pairing("dev-2", "linux1.lan", "ep-2"))
        .unwrap();
    assert_eq!(id2, "dev-2");
    assert!(changed2);
    let c2 = remote.status();
    assert_eq!(c2.active_host_id, "dev-2");
    assert!(remote.is_remote());
    assert_eq!(c2.hosts.len(), 3);
    assert_eq!(c2.hosts[0].id, "local");
    assert_eq!(c2.hosts[1].id, "dev-1");
    assert_eq!(c2.hosts[2].id, "dev-2");

    remote.rename_host_state("local", "本机工作站").unwrap();
    remote.rename_host_state("dev-1", "公司 Mac").unwrap();
    let c_renamed = remote.status();
    assert_eq!(c_renamed.hosts[0].name, "本机工作站");
    assert_eq!(c_renamed.hosts[0].alias.as_deref(), Some("本机工作站"));
    assert_eq!(c_renamed.hosts[1].name, "公司 Mac");
    assert_eq!(c_renamed.hosts[1].alias.as_deref(), Some("公司 Mac"));

    let (id1_new, _, replaced_devs) = remote
        .upsert_host_state(sample_pairing("dev-1b", "mac1.local", "ep-1"))
        .unwrap();
    assert_eq!(id1_new, "dev-1b");
    assert_eq!(replaced_devs, vec!["dev-1".to_owned()]);
    let c_dedup = remote.status();
    assert_eq!(c_dedup.hosts.len(), 3);
    assert_eq!(c_dedup.hosts[1].id, "dev-1b");
    assert_eq!(c_dedup.hosts[1].name, "公司 Mac");
    assert_eq!(c_dedup.active_host_id, "dev-1b");

    // Alias equal to cleaned raw_host clears alias rather than freezing hostname.
    remote.rename_host_state("dev-1b", "mac1").unwrap();
    let c_equal = remote.status();
    assert_eq!(c_equal.hosts[1].name, "mac1");
    assert_eq!(c_equal.hosts[1].alias, None);

    remote.rename_host_state("dev-1b", "   ").unwrap();
    let c_cleared = remote.status();
    assert_eq!(c_cleared.hosts[1].name, "mac1");
    assert_eq!(c_cleared.hosts[1].alias, None);

    // Explicit host_id target lookup for reconnect.
    assert!(remote.resolve_reconnect_target("local").unwrap().is_none());
    assert_eq!(
        remote.resolve_reconnect_target("dev-2").unwrap().unwrap().id,
        "dev-2"
    );
    assert!(remote.resolve_reconnect_target("missing").is_err());

    assert!(remote.switch_host_state("local").unwrap());
    assert_eq!(remote.status().active_host_id, "local");
    assert!(!remote.is_remote());
    assert!(remote.switch_host_state("missing").is_err());

    assert!(remote.switch_host_state("dev-1b").unwrap());
    assert!(remote.forget_host_state("local").is_err());
    assert!(remote.forget_host_state("missing").is_err());
    let (removed, was_active) = remote.forget_host_state("dev-1b").unwrap();
    assert_eq!(removed.id, "dev-1b");
    assert!(was_active);
    let c_after = remote.status();
    assert_eq!(c_after.active_host_id, "local");
    assert!(!remote.is_remote());
    assert_eq!(c_after.hosts.len(), 2);
    assert_eq!(c_after.hosts[0].id, "local");
    assert_eq!(c_after.hosts[1].id, "dev-2");
}

#[test]
fn extracts_info_machine_metadata() {
    let mac: HubInfoPayload = serde_json::from_value(json!({
        "machine": { "os": "Macos", "hostname": "studio.local" }
    }))
    .unwrap();
    assert_eq!(
        extract_info_machine(&mac),
        (Some("macos"), Some("studio.local".to_owned()))
    );

    let blank: HubInfoPayload = serde_json::from_value(json!({
        "machine": { "os": "win32", "hostname": "   " }
    }))
    .unwrap();
    assert_eq!(extract_info_machine(&blank), (Some("windows"), None));

    let empty = HubInfoPayload::default();
    assert_eq!(extract_info_machine(&empty), (None, None));
}

#[test]
fn integration_two_real_hubs_authoritative_summary_uses_single_info_request() {
    block_on(async {
        let hub_a = FakeHubServer::start(FakeHubState::new(
            "tok-a-123456",
            "macos",
            "Mac-A.local",
            Some((0, 2)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "tok-b-123456",
            "linux",
            "Linux-B.lan",
            Some((3, 1)),
        ))
        .await;

        let client = test_client();
        let hub_a_handle = hub_a.hub(Some("dev-a"), Some(1));
        let hub_b_handle = hub_b.hub(Some("dev-b"), Some(1));
        let prev = HostStats::default();
        let (res_a, res_b) = tokio::join!(
            poll_hub_stats(&client, &hub_a_handle, &prev),
            poll_hub_stats(&client, &hub_b_handle, &prev),
        );
        let stats_a = res_a.expect("poll Hub A");
        let stats_b = res_b.expect("poll Hub B");

        assert_eq!(stats_a.waiting_count, 0);
        assert_eq!(stats_a.running_count, 2);
        assert_eq!(stats_a.os, Some("macos"));
        assert_eq!(stats_a.raw_host.as_deref(), Some("Mac-A.local"));

        assert_eq!(stats_b.waiting_count, 3);
        assert_eq!(stats_b.running_count, 1);
        assert_eq!(stats_b.os, Some("linux"));
        assert_eq!(stats_b.raw_host.as_deref(), Some("Linux-B.lan"));

        assert_eq!(hub_a.state.info_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_a.state.unexpected_hits.load(Ordering::SeqCst), 0);
        assert_eq!(hub_b.state.info_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_b.state.unexpected_hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn integration_missing_summary_returns_zero_counts_without_extra_requests() {
    block_on(async {
        let server = FakeHubServer::start(FakeHubState::new(
            "tok-no-summary",
            "macos",
            "NoSummary-Mac.local",
            None,
        ))
        .await;
        let prev = HostStats {
            os: Some("linux"),
            raw_host: Some("Prev-Host".into()),
            rtt_ms: Some(12),
            waiting_count: 5,
            running_count: 4,
        };
        let stats = poll_hub_stats(
            &test_client(),
            &server.hub(Some("dev-nosum"), Some(1)),
            &prev,
        )
        .await
        .expect("poll Hub without summary");

        assert_eq!(stats.waiting_count, 0);
        assert_eq!(stats.running_count, 0);
        assert_eq!(stats.os, Some("macos"));
        assert_eq!(stats.raw_host.as_deref(), Some("NoSummary-Mac.local"));
        assert_eq!(server.state.info_hits.load(Ordering::SeqCst), 1);
        assert_eq!(server.state.unexpected_hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn integration_two_hubs_canonical_rename_sync_persists_and_clears_stale_alias() {
    block_on(async {
        let hub_a = FakeHubServer::start(FakeHubState::new(
            "tok-a-rename",
            "macos",
            "Mac-A",
            Some((0, 0)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "tok-b-rename",
            "macos",
            "Mac-B",
            Some((0, 0)),
        ))
        .await;

        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        remote
            .upsert_host_state(sample_pairing("dev-a", "Mac-A", "ep-a"))
            .unwrap();
        remote
            .upsert_host_state(sample_pairing("dev-b", "Mac-B", "ep-b"))
            .unwrap();
        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-rename", 1);
        attach_connected_runtime(&remote, "dev-b", hub_b.port, "tok-b-rename", 1);

        // Set a stale alias on Hub B and verify it initially overrides raw_host.
        remote.rename_host_state("dev-b", "Old-B").unwrap();
        let before = remote.status();
        let host_b = before.hosts.iter().find(|h| h.id == "dev-b").unwrap();
        assert_eq!(host_b.name, "Old-B");
        assert_eq!(host_b.alias.as_deref(), Some("Old-B"));

        // Canonical rename of Hub B via POST /v1/hub/name -> updates raw_host, persists target.host, clears alias.
        let client = test_client();
        let connected_b = remote.connected_remote_hub("dev-b").unwrap();
        remote
            .rename_host_against_hub(&client, "dev-b", connected_b, "Studio-A")
            .await
            .unwrap();

        assert_eq!(hub_b.state.rename_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_b.state.hostname.lock().unwrap().as_str(), "Studio-A");

        let after = remote.status();
        let host_b = after.hosts.iter().find(|h| h.id == "dev-b").unwrap();
        assert_eq!(host_b.name, "Studio-A");
        assert_eq!(host_b.raw_host, "Studio-A");
        assert_eq!(host_b.alias, None);

        // Persisted to remote-v2.json across reload.
        let reloaded = Remote::from_dir(dir.path());
        let host_b_reloaded = reloaded
            .status()
            .hosts
            .into_iter()
            .find(|h| h.id == "dev-b")
            .unwrap();
        assert_eq!(host_b_reloaded.name, "Studio-A");
        assert_eq!(host_b_reloaded.raw_host, "Studio-A");
        assert_eq!(host_b_reloaded.alias, None);

        // Intercepted POST /v1/hub/name response (from Devices page via hub_request) also syncs & clears alias.
        remote.rename_host_state("local", "StaleLocal").unwrap();
        let local_hub = hub_a.hub(None, None);
        let resp_body = json!({
            "machine": { "os": "macos", "hostname": "Canonical-Local" },
            "summary": { "waiting_count": 0, "running_count": 0 }
        })
        .to_string();
        assert!(remote.note_hub_name_updated(&local_hub, &resp_body));
        let local_after = remote.status();
        assert_eq!(local_after.hosts[0].name, "Canonical-Local");
        assert_eq!(local_after.hosts[0].alias, None);

        // External rename discovered during poll_remote_loop persists target.host.
        *hub_a.state.hostname.lock().unwrap() = "Mac-A-External".into();
        let polled_a =
            poll_hub_stats(&client, &hub_a.hub(Some("dev-a"), Some(1)), &HostStats::default())
                .await
                .unwrap();
        assert!(remote.apply_remote_poll_stats("dev-a", 1, polled_a));
        let reloaded_a = Remote::from_dir(dir.path());
        let host_a = reloaded_a
            .status()
            .hosts
            .into_iter()
            .find(|h| h.id == "dev-a")
            .unwrap();
        assert_eq!(host_a.raw_host, "Mac-A-External");
        assert_eq!(host_a.name, "Mac-A-External");

        // Non-admin 403 falls back to alias without failing.
        hub_b.state.admin_allowed.store(false, Ordering::SeqCst);
        let connected_b = remote.connected_remote_hub("dev-b").unwrap();
        remote
            .rename_host_against_hub(&client, "dev-b", connected_b, "Remark-B")
            .await
            .unwrap();
        let host_b = remote
            .status()
            .hosts
            .into_iter()
            .find(|h| h.id == "dev-b")
            .unwrap();
        assert_eq!(host_b.name, "Remark-B");
        assert_eq!(host_b.alias.as_deref(), Some("Remark-B"));
    });
}

#[test]
fn integration_revocation_deletes_host_switches_to_local_persists_and_dismisses_notice() {
    block_on(async {
        let hub_a = FakeHubServer::start(FakeHubState::new(
            "tok-a-alive",
            "macos",
            "Mac-A",
            Some((1, 1)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "tok-b-revoke",
            "macos",
            "Mac-B",
            Some((0, 0)),
        ))
        .await;

        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        remote
            .upsert_host_state(sample_pairing("dev-a", "Mac-A", "ep-a"))
            .unwrap();
        remote
            .upsert_host_state(sample_pairing("dev-b", "Mac-B", "ep-b"))
            .unwrap();
        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-alive", 1);
        attach_connected_runtime(&remote, "dev-b", hub_b.port, "tok-b-revoke", 1);
        assert_eq!(remote.status().active_host_id, "dev-b");

        let mut switch_rx = remote.subscribe_active_switch();
        let _ = *switch_rx.borrow_and_update();

        // Revoke Hub B -> real HTTP 401 -> unauthorized() cleans up atomically.
        hub_b.state.revoked.store(true, Ordering::SeqCst);
        let client = test_client();
        let hub_b_handle = remote.active_hub().await.expect("active Hub B");
        assert!(matches!(
            poll_hub_stats(&client, &hub_b_handle, &HostStats::default()).await,
            Err(PollError::Unauthorized)
        ));

        assert!(remote.unauthorized(&hub_b_handle));
        // Duplicate 401 is a safe no-op.
        assert!(!remote.unauthorized(&hub_b_handle));
        assert!(switch_rx.has_changed().unwrap());

        let after = remote.status();
        assert_eq!(after.active_host_id, "local");
        assert!(!remote.is_remote());
        assert!(after.hosts.iter().all(|h| h.id != "dev-b"));
        assert!(after.hosts.iter().any(|h| h.id == "dev-a"));
        let notice = after
            .revoked_notice
            .as_deref()
            .expect("revoked notice set");
        assert!(notice.contains("Mac-B"), "notice={notice}");

        // Persisted removal on disk.
        let reloaded = Remote::from_dir(dir.path());
        assert_eq!(reloaded.status().active_host_id, "local");
        assert!(reloaded.status().hosts.iter().all(|h| h.id != "dev-b"));
        assert!(reloaded.status().hosts.iter().any(|h| h.id == "dev-a"));

        // Hub A remains completely healthy.
        let stats_a = poll_hub_stats(
            &client,
            &hub_a.hub(Some("dev-a"), Some(1)),
            &HostStats::default(),
        )
        .await
        .expect("Hub A still reachable");
        assert_eq!(stats_a.waiting_count, 1);
        assert_eq!(stats_a.running_count, 1);

        // Dismissing revoked notice clears it from Connection and omits JSON field.
        remote.dismiss_revoked_notice();
        let dismissed = remote.status();
        assert!(dismissed.revoked_notice.is_none());
        let json = serde_json::to_value(&dismissed).unwrap();
        assert!(json.get("revokedNotice").is_none());
        assert!(json.get("mode").is_none());
        assert!(json.get("remote").is_none());
        assert!(json.get("tunnel").is_none());
    });
}

#[test]
fn integration_revoking_inactive_host_preserves_active_host() {
    block_on(async {
        let hub_a = FakeHubServer::start(FakeHubState::new(
            "tok-a-active",
            "macos",
            "Mac-A",
            Some((0, 0)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "tok-b-inactive",
            "macos",
            "Mac-B",
            Some((0, 0)),
        ))
        .await;

        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        remote
            .upsert_host_state(sample_pairing("dev-a", "Mac-A", "ep-a"))
            .unwrap();
        remote
            .upsert_host_state(sample_pairing("dev-b", "Mac-B", "ep-b"))
            .unwrap();
        remote.switch_host_state("dev-a").unwrap();
        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-active", 1);
        attach_connected_runtime(&remote, "dev-b", hub_b.port, "tok-b-inactive", 1);

        let mut switch_rx = remote.subscribe_active_switch();
        let _ = *switch_rx.borrow_and_update();

        assert!(remote.unauthorized(&hub_b.hub(Some("dev-b"), Some(1))));
        assert!(!switch_rx.has_changed().unwrap());

        let status = remote.status();
        assert_eq!(status.active_host_id, "dev-a");
        assert!(remote.is_remote());
        assert!(status.hosts.iter().all(|h| h.id != "dev-b"));
        assert!(status.revoked_notice.as_deref().unwrap().contains("Mac-B"));
    });
}
