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
    pool::{PollError, extract_info_fields, poll_hub_stats, post_self_device_name},
    state::{HostRuntime, HostStats},
    store::{clean_host_name, loopback, validate_client_name},
    tunnel::parse_link_path_event,
    types::{HubInfoPayload, Link, Pairing, Route, Target, Tunnel},
};

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tauri::async_runtime::block_on(future)
}

fn sample_link_pairing(device_id: &str, host: &str, endpoint: &str) -> Pairing {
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

fn sample_direct_pairing(device_id: &str, host: &str, url: &str) -> Pairing {
    Pairing {
        target: Target {
            host: host.to_owned(),
        },
        route: Route::Direct {
            url: url.to_owned(),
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
                base_url: Some(loopback(port).unwrap()),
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
    hub_id: String,
    token: String,
    os: String,
    hostname: Arc<Mutex<String>>,
    device_name: Arc<Mutex<String>>,
    summary: Arc<Mutex<Option<(u32, u32)>>>,
    revoked: Arc<AtomicBool>,
    admin_allowed: Arc<AtomicBool>,
    info_hits: Arc<AtomicUsize>,
    rename_hits: Arc<AtomicUsize>,
    self_rename_hits: Arc<AtomicUsize>,
    unexpected_hits: Arc<AtomicUsize>,
}

impl FakeHubState {
    fn new(
        hub_id: &str,
        token: &str,
        os: &str,
        hostname: &str,
        summary: Option<(u32, u32)>,
    ) -> Self {
        Self {
            hub_id: hub_id.to_owned(),
            token: token.to_owned(),
            os: os.to_owned(),
            hostname: Arc::new(Mutex::new(hostname.to_owned())),
            device_name: Arc::new(Mutex::new("laptop".to_owned())),
            summary: Arc::new(Mutex::new(summary)),
            revoked: Arc::new(AtomicBool::new(false)),
            admin_allowed: Arc::new(AtomicBool::new(true)),
            info_hits: Arc::new(AtomicUsize::new(0)),
            rename_hits: Arc::new(AtomicUsize::new(0)),
            self_rename_hits: Arc::new(AtomicUsize::new(0)),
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
            "hub_id": self.hub_id,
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
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": { "code": "forbidden", "message": "需要管理员权限" } })),
                );
            }
            *st.hostname.lock().expect("hostname") = req.name.trim().to_owned();
            (StatusCode::OK, Json(st.info_json()))
        }

        async fn set_self_name(
            State(st): State<FakeHubState>,
            headers: HeaderMap,
            Json(req): Json<RenameReq>,
        ) -> (StatusCode, Json<Value>) {
            st.self_rename_hits.fetch_add(1, Ordering::SeqCst);
            if !st.authorized(&headers) {
                return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "revoked" })));
            }
            let name = req.name.trim().to_owned();
            *st.device_name.lock().expect("device_name") = name.clone();
            (
                StatusCode::OK,
                Json(json!({ "id": "dev-self", "name": name, "level": "admin" })),
            )
        }

        async fn unexpected(State(st): State<FakeHubState>) -> (StatusCode, Json<Value>) {
            st.unexpected_hits.fetch_add(1, Ordering::SeqCst);
            (StatusCode::NOT_FOUND, Json(json!({ "error": "unexpected" })))
        }

        let app = Router::new()
            .route("/v1/info", get(get_info))
            .route("/v1/hub/name", post(set_name))
            .route("/v1/devices/self/name", post(set_self_name))
            .fallback(unexpected)
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tauri::async_runtime::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            port,
            state,
            handle,
        }
    }

    fn hub(&self, host_id: &str, generation: u64) -> Hub {
        Hub {
            base: loopback(self.port).unwrap(),
            token: self.state.token.clone(),
            host_id: host_id.to_owned(),
            device_id: host_id.to_owned(),
            generation,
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
fn validates_unicode_client_names_matching_hub_rules() {
    assert_eq!(
        validate_client_name("  我的 MacBook Pro 🚀 ").unwrap(),
        "我的 MacBook Pro 🚀"
    );
    assert!(validate_client_name("").is_err());
    assert!(validate_client_name("   ").is_err());
    assert!(validate_client_name("bad\nname").is_err());
    assert!(validate_client_name("bad\0name").is_err());
    assert!(validate_client_name(&"名".repeat(64)).is_ok());
    assert!(validate_client_name(&"名".repeat(65)).is_err());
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
fn cleans_host_names_without_alias() {
    assert_eq!(clean_host_name("MacBook-Pro.local"), "MacBook-Pro");
    assert_eq!(clean_host_name("office-box.LAN."), "office-box");
    assert_eq!(clean_host_name("  我的主机.local  "), "我的主机");
}

#[test]
fn loads_saves_and_normalizes_uniform_pure_client_remote_v2_json() {
    let dir = tempfile::tempdir().unwrap();

    // Empty dir starts with zero hosts, empty active_host_id, and default client_name.
    let remote = Remote::from_dir(dir.path());
    let conn = remote.status();
    assert_eq!(conn.active_host_id, "");
    assert!(conn.hosts.is_empty());
    assert!(!conn.client_name.is_empty());
    assert!(remote.workspace_key().is_none());
    assert!(remote.active_summary().is_none());

    // Loading remote-v2.json preserves client_name, direct & link routes, and deduplicates hub_id.
    let v2 = json!({
        "active_host_id": "dev-direct",
        "client_name": "办公室 Mac",
        "hosts": [
            {
                "id": "dev-link-dup",
                "hub_id": "hub-same",
                "pairing": sample_link_pairing("dev-link-dup", "LocalMac.local", "ep-1")
            },
            {
                "id": "dev-direct",
                "hub_id": "hub-same",
                "pairing": sample_direct_pairing("dev-direct", "LocalMac.local", "http://127.0.0.1:4123")
            },
            {
                "id": "dev-gpu",
                "hub_id": "hub-gpu",
                "pairing": sample_link_pairing("dev-gpu", "gpu-box.lan", "ep-gpu")
            }
        ]
    });
    fs::write(
        dir.path().join("remote-v2.json"),
        serde_json::to_vec(&v2).unwrap(),
    )
    .unwrap();
    let loaded = Remote::from_dir(dir.path());
    let loaded_conn = loaded.status();
    assert_eq!(loaded_conn.client_name, "办公室 Mac");
    assert_eq!(loaded_conn.active_host_id, "dev-direct");
    assert_eq!(loaded_conn.hosts.len(), 2);
    assert_eq!(loaded_conn.hosts[0].id, "dev-direct");
    assert_eq!(loaded_conn.hosts[0].via, "direct");
    assert_eq!(loaded_conn.hosts[0].hub_id.as_deref(), Some("hub-same"));
    assert_eq!(loaded_conn.hosts[0].name, "LocalMac");
    assert_eq!(loaded_conn.hosts[1].id, "dev-gpu");
    assert_eq!(loaded_conn.hosts[1].via, "link");
    assert_eq!(loaded_conn.hosts[1].name, "gpu-box");
    assert_eq!(loaded.workspace_key().as_deref(), Some("device:dev-direct"));
}

#[test]
fn deduplicates_hosts_by_hub_id_across_link_and_direct_routes() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());

        // First connect local Hub via Direct route.
        let (id1, changed1, replaced1) = remote
            .upsert_host_state(
                sample_direct_pairing("dev-local-1", "MyMac.local", "http://127.0.0.1:4123"),
                Some("hub-uuid-1".into()),
            )
            .await
            .unwrap();
        assert_eq!(id1, "dev-local-1");
        assert!(changed1);
        assert!(replaced1.is_empty());

        // Pairing the same Hub via iroh Link (self-pairing) deduplicates by hub_id in-place!
        let (id2, changed2, replaced2) = remote
            .upsert_host_state(
                sample_link_pairing("dev-link-2", "MyMac.local", "ep-self"),
                Some("hub-uuid-1".into()),
            )
            .await
            .unwrap();
        assert_eq!(id2, "dev-link-2");
        assert!(changed2);
        assert_eq!(replaced2, vec!["dev-local-1".to_owned()]);
        assert_eq!(remote.status().hosts.len(), 1);
        assert_eq!(remote.status().hosts[0].id, "dev-link-2");
        assert_eq!(remote.status().hosts[0].hub_id.as_deref(), Some("hub-uuid-1"));

        // Add a second distinct Hub, switch between them, and forget the active host.
        remote
            .upsert_host_state(
                sample_link_pairing("dev-b", "gpu.lan", "ep-b"),
                Some("hub-uuid-2".into()),
            )
            .await
            .unwrap();
        assert_eq!(remote.status().hosts.len(), 2);
        assert_eq!(remote.status().active_host_id, "dev-b");

        assert!(remote.switch_host_state("dev-link-2").await.unwrap());
        assert_eq!(remote.status().active_host_id, "dev-link-2");

        let (removed, was_active) = remote.forget_host_state("dev-link-2").await.unwrap();
        assert_eq!(removed.id, "dev-link-2");
        assert!(was_active);
        // Falls back to remaining host "dev-b", NEVER "local".
        assert_eq!(remote.status().active_host_id, "dev-b");
        assert_eq!(remote.status().hosts.len(), 1);

        // Forgetting the last host resets active_host_id to "".
        remote.forget_host_state("dev-b").await.unwrap();
        assert_eq!(remote.status().active_host_id, "");
        assert!(remote.status().hosts.is_empty());
    });
}

#[test]
fn extracts_info_hub_id_and_machine_metadata() {
    let payload: HubInfoPayload = serde_json::from_str(
        r#"{"hub_id":"hub-42","machine":{"os":"Darwin","hostname":"Studio.local"}}"#,
    )
    .unwrap();
    assert_eq!(
        extract_info_fields(&payload),
        (
            Some("hub-42".into()),
            Some("macos"),
            Some("Studio.local".into())
        )
    );
}

#[test]
fn integration_two_real_hubs_authoritative_summary_and_client_name_sync() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        let client = test_client();

        let hub_a = FakeHubServer::start(FakeHubState::new(
            "hub-a",
            "tok-a-12345",
            "macos",
            "workstation.local",
            Some((3, 2)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "hub-b",
            "tok-b-67890",
            "linux",
            "GPU-Box.lan",
            Some((1, 4)),
        ))
        .await;

        remote
            .upsert_host_state(
                sample_link_pairing("dev-a", "workstation.local", "ep-a"),
                Some("hub-a".into()),
            )
            .await
            .unwrap();
        remote
            .upsert_host_state(
                sample_direct_pairing("dev-b", "GPU-Box.lan", &format!("http://127.0.0.1:{}", hub_b.port)),
                Some("hub-b".into()),
            )
            .await
            .unwrap();
        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-12345", 1);
        attach_connected_runtime(&remote, "dev-b", hub_b.port, "tok-b-67890", 1);

        let stats_a = poll_hub_stats(&client, &hub_a.hub("dev-a", 1), &HostStats::default())
            .await
            .unwrap();
        let stats_b = poll_hub_stats(&client, &hub_b.hub("dev-b", 1), &HostStats::default())
            .await
            .unwrap();
        assert!(remote.apply_poll_stats("dev-a", 1, stats_a).await);
        assert!(remote.apply_poll_stats("dev-b", 1, stats_b).await);

        assert_eq!(hub_a.state.info_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_b.state.info_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_a.state.unexpected_hits.load(Ordering::SeqCst), 0);
        assert_eq!(hub_b.state.unexpected_hits.load(Ordering::SeqCst), 0);

        // Set Unicode client name and push to every connected hub.
        let (clean, hubs) = remote.set_client_name_state("  主力桌面端  ").await.unwrap();
        assert_eq!(clean, "主力桌面端");
        assert_eq!(hubs.len(), 2);
        for h in hubs {
            let dev = post_self_device_name(&client, &h, &clean).await.unwrap();
            remote.sync_device_meta(&h.host_id, &dev.name).await;
        }
        assert_eq!(hub_a.state.self_rename_hits.load(Ordering::SeqCst), 1);
        assert_eq!(hub_b.state.self_rename_hits.load(Ordering::SeqCst), 1);
        assert_eq!(*hub_a.state.device_name.lock().unwrap(), "主力桌面端");
        assert_eq!(*hub_b.state.device_name.lock().unwrap(), "主力桌面端");

        let conn = remote.status();
        assert_eq!(conn.client_name, "主力桌面端");
        assert_eq!(conn.hosts[0].device_name.as_deref(), Some("主力桌面端"));
        assert_eq!(conn.hosts[1].device_name.as_deref(), Some("主力桌面端"));
    });
}

#[test]
fn integration_canonical_rename_strictly_errors_on_403_and_offline() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        let client = test_client();

        let hub_a = FakeHubServer::start(FakeHubState::new(
            "hub-a",
            "tok-a-12345",
            "macos",
            "OldMac.local",
            Some((0, 0)),
        ))
        .await;

        remote
            .upsert_host_state(
                sample_link_pairing("dev-a", "OldMac.local", "ep-a"),
                Some("hub-a".into()),
            )
            .await
            .unwrap();

        // Offline host strictly rejects rename (zero local alias fallback!).
        let offline_err = remote
            .rename_host_against_hub(&client, "dev-a", "NewName")
            .await
            .unwrap_err();
        assert!(offline_err.contains("离线"), "{offline_err}");

        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-12345", 1);

        // Admin rename succeeds canonically and updates persisted target.host.
        remote
            .rename_host_against_hub(&client, "dev-a", "工作站")
            .await
            .unwrap();
        assert_eq!(*hub_a.state.hostname.lock().unwrap(), "工作站");
        assert_eq!(remote.status().hosts[0].name, "工作站");
        assert_eq!(Remote::from_dir(dir.path()).status().hosts[0].name, "工作站");

        // Non-admin 403 surfaces real error and leaves canonical name untouched.
        hub_a.state.admin_allowed.store(false, Ordering::SeqCst);
        let err = remote
            .rename_host_against_hub(&client, "dev-a", "非法别名")
            .await
            .unwrap_err();
        assert!(err.contains("管理员"), "{err}");
        assert_eq!(remote.status().hosts[0].name, "工作站");
    });
}

#[test]
fn integration_revocation_deletes_host_falls_back_to_next_or_empty_and_dismisses_notice() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());
        let client = test_client();

        let hub_a = FakeHubServer::start(FakeHubState::new(
            "hub-a",
            "tok-a-12345",
            "macos",
            "Alpha.local",
            Some((0, 0)),
        ))
        .await;
        let hub_b = FakeHubServer::start(FakeHubState::new(
            "hub-b",
            "tok-b-67890",
            "linux",
            "Beta.lan",
            Some((0, 0)),
        ))
        .await;

        remote
            .upsert_host_state(
                sample_link_pairing("dev-a", "Alpha.local", "ep-a"),
                Some("hub-a".into()),
            )
            .await
            .unwrap();
        remote
            .upsert_host_state(
                sample_link_pairing("dev-b", "Beta.lan", "ep-b"),
                Some("hub-b".into()),
            )
            .await
            .unwrap();
        attach_connected_runtime(&remote, "dev-a", hub_a.port, "tok-a-12345", 1);
        attach_connected_runtime(&remote, "dev-b", hub_b.port, "tok-b-67890", 1);

        // Active host is dev-b; revoke dev-b -> falls back to dev-a.
        hub_b.state.revoked.store(true, Ordering::SeqCst);
        let err = poll_hub_stats(&client, &hub_b.hub("dev-b", 1), &HostStats::default())
            .await
            .unwrap_err();
        assert!(matches!(err, PollError::Unauthorized));
        assert!(remote.handle_revoked("dev-b", 1).await);

        let conn = remote.status();
        assert_eq!(conn.active_host_id, "dev-a");
        assert_eq!(conn.hosts.len(), 1);
        assert!(
            conn.revoked_notice
                .as_deref()
                .is_some_and(|n| n.contains("Beta")),
            "{:?}",
            conn.revoked_notice
        );

        remote.dismiss_revoked_notice();
        assert_eq!(remote.status().revoked_notice, None);

        // Revoking the final host dev-a resets active_host_id to "".
        assert!(remote.handle_revoked("dev-a", 1).await);
        assert_eq!(remote.status().active_host_id, "");
        assert!(remote.status().hosts.is_empty());
    });
}

#[test]
fn find_host_by_hub_id_or_direct_url_reuses_existing_host_without_duplicates() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());

        // Save a local Direct host and a remote Link host.
        remote
            .upsert_host_state(
                sample_direct_pairing("dev-local-1", "MyMac.local", "http://127.0.0.1:4123"),
                Some("hub-local-1".into()),
            )
            .await
            .unwrap();
        remote
            .upsert_host_state(
                sample_link_pairing("dev-remote-1", "gpu.lan", "ep-gpu"),
                Some("hub-remote-1".into()),
            )
            .await
            .unwrap();
        // Active host is currently dev-remote-1.
        assert_eq!(remote.status().active_host_id, "dev-remote-1");

        // 1. Lookup by hub_id succeeds even when the local Hub restarted on a new port.
        assert_eq!(
            remote.find_host_by_hub_id_or_direct_url(Some("hub-local-1"), "http://127.0.0.1:5999"),
            Some((
                "dev-local-1".to_owned(),
                "dev-local-1".to_owned(),
                "http://127.0.0.1:4123".to_owned(),
            ))
        );

        // 2. Lookup by Direct URL (normalized, ignoring trailing slash / case) succeeds when hub_id is absent.
        assert_eq!(
            remote.find_host_by_hub_id_or_direct_url(None, "HTTP://127.0.0.1:4123/"),
            Some((
                "dev-local-1".to_owned(),
                "dev-local-1".to_owned(),
                "http://127.0.0.1:4123".to_owned(),
            ))
        );

        // 3. Lookup by hub_id also matches a Link-routed host (returns empty saved_route_url).
        assert_eq!(
            remote.find_host_by_hub_id_or_direct_url(Some("hub-remote-1"), "http://127.0.0.1:9999"),
            Some((
                "dev-remote-1".to_owned(),
                "dev-remote-1".to_owned(),
                String::new(),
            ))
        );

        // 4. Unknown hub_id and URL return None.
        assert_eq!(
            remote.find_host_by_hub_id_or_direct_url(Some("hub-other"), "http://127.0.0.1:8888"),
            None
        );

        // 5. Updating Direct URL on restart without activate=true preserves active_host_id and avoids duplicates.
        let (updated_pairing, active_changed, route_changed, is_active) = remote
            .update_direct_host_state(
                "dev-local-1",
                "http://127.0.0.1:5999/",
                Some("hub-local-1".into()),
                Some("Workstation-A.local".into()),
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            updated_pairing.route,
            Route::Direct {
                url: "http://127.0.0.1:5999".to_owned()
            }
        );
        assert!(!active_changed);
        assert!(route_changed);
        assert!(!is_active);
        assert_eq!(remote.status().active_host_id, "dev-remote-1");
        assert_eq!(remote.status().hosts.len(), 2);

        // 6. Reusing with activate=true switches active_host_id to dev-local-1 and persists on disk.
        let (_, active_changed, route_changed, is_active) = remote
            .update_direct_host_state(
                "dev-local-1",
                "http://127.0.0.1:5999",
                Some("hub-local-1".into()),
                None,
                true,
            )
            .await
            .unwrap();
        assert!(active_changed);
        assert!(!route_changed);
        assert!(is_active);
        let reloaded = Remote::from_dir(dir.path());
        let conn = reloaded.status();
        assert_eq!(conn.active_host_id, "dev-local-1");
        assert_eq!(conn.hosts.len(), 2);
        assert_eq!(conn.hosts[0].id, "dev-local-1");
        assert_eq!(conn.hosts[0].name, "Workstation-A");
        assert_eq!(
            reloaded.find_host_by_hub_id_or_direct_url(Some("hub-local-1"), "http://127.0.0.1:5999"),
            Some((
                "dev-local-1".to_owned(),
                "dev-local-1".to_owned(),
                "http://127.0.0.1:5999".to_owned(),
            ))
        );
    });
}

#[test]
fn upsert_host_state_deduplicates_when_existing_hub_id_was_only_in_runtime_stats() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());

        // Legacy saved host with hub_id=None, later discovered in runtime stats.
        remote
            .upsert_host_state(
                sample_direct_pairing("dev-old", "MyMac.local", "http://127.0.0.1:4123"),
                None,
            )
            .await
            .unwrap();
        {
            let mut state = remote.state.lock().expect("remote state");
            state.hosts.insert(
                "dev-old".to_owned(),
                HostRuntime {
                    tunnel: Tunnel::connecting(),
                    token: None,
                    stats: HostStats {
                        hub_id: Some("hub-discovered".to_owned()),
                        ..HostStats::default()
                    },
                    generation: 1,
                    worker: None,
                },
            );
        }

        // Lookup by hub_id finds it via runtime stats, and upsert deduplicates in place.
        assert_eq!(
            remote.find_host_by_hub_id_or_direct_url(Some("hub-discovered"), "http://127.0.0.1:7777"),
            Some((
                "dev-old".to_owned(),
                "dev-old".to_owned(),
                "http://127.0.0.1:4123".to_owned(),
            ))
        );
        let (new_id, _, replaced) = remote
            .upsert_host_state(
                sample_link_pairing("dev-new", "MyMac.local", "ep-self"),
                Some("hub-discovered".into()),
            )
            .await
            .unwrap();
        assert_eq!(new_id, "dev-new");
        assert_eq!(replaced, vec!["dev-old".to_owned()]);
        assert_eq!(remote.status().hosts.len(), 1);
        assert_eq!(remote.status().hosts[0].id, "dev-new");
    });
}

#[test]
fn self_link_pair_is_rejected_when_hub_id_matches_local_machine() {
    use super::commands::reject_self_link_pair;
    let err = reject_self_link_pair(Some("HUB-SELF-123"), Some(" hub-self-123 ")).unwrap_err();
    assert!(err.contains("不能使用配对码配对当前本机"), "unexpected error: {err}");
    assert!(reject_self_link_pair(Some("hub-remote-456"), Some("hub-self-123")).is_ok());
    assert!(reject_self_link_pair(Some("hub-remote-456"), None).is_ok());
}

#[test]
fn apply_hub_info_notifies_active_switch_when_deduplicating_active_duplicate() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::from_dir(dir.path());

        remote
            .upsert_host_state(
                sample_direct_pairing("dev-old", "HostA.local", "http://127.0.0.1:4123"),
                None,
            )
            .await
            .unwrap();
        remote
            .upsert_host_state(
                sample_link_pairing("dev-new", "HostA.local", "ep-new"),
                None,
            )
            .await
            .unwrap();
        assert!(remote.switch_host_state("dev-old").await.unwrap());
        assert_eq!(remote.active_host_id().as_deref(), Some("dev-old"));

        {
            let mut state = remote.state.lock().unwrap();
            let old = state.saved.hosts.iter_mut().find(|h| h.id == "dev-old").unwrap();
            old.hub_id = Some("hub-shared".to_owned());
        }

        let mut switch_rx = remote.subscribe_active_switch();
        let _ = switch_rx.borrow_and_update();

        let updated = remote
            .apply_hub_info(
                "dev-new",
                &HubInfoPayload {
                    hub_id: Some("hub-shared".to_owned()),
                    version: None,
                    machine: None,
                    summary: None,
                },
            )
            .await;
        assert!(updated);
        assert_eq!(remote.active_host_id().as_deref(), Some("dev-new"));
        assert_eq!(remote.status().hosts.len(), 1);
        assert!(
            switch_rx.has_changed().unwrap(),
            "deduplicating active dup_id into host_id must emit active switch notification"
        );
    });
}
