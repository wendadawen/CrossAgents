use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State as AxumState},
    http::{HeaderMap, StatusCode as AxumStatusCode},
    routing::{delete, get},
};
use serde_json::{Value, json};

use super::*;

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tauri::async_runtime::block_on(future)
}

fn test_client() -> Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder().no_proxy().build().expect("test client")
}

fn device(id: &str, name: &str, os: Option<&str>, last_seen_at: Option<&str>) -> HubDeviceRecord {
    HubDeviceRecord {
        id: id.to_owned(),
        name: name.to_owned(),
        os: os.map(str::to_owned),
        last_seen_at: last_seen_at.map(str::to_owned),
        revoked_at: None,
    }
}

#[test]
fn parses_hub_json_with_and_without_version() {
    assert_eq!(
        parse_hub_file(br#"{"pid":123,"port":4789,"version":" 0.6.1 "}"#),
        Some(HubFile {
            port: 4789,
            version: Some("0.6.1".to_owned()),
        })
    );
    assert_eq!(
        parse_hub_file(br#"{"port":4789}"#),
        Some(HubFile {
            port: 4789,
            version: None,
        })
    );
    assert_eq!(
        parse_hub_file(br#"{"port":4789,"version":"   "}"#),
        Some(HubFile {
            port: 4789,
            version: None,
        })
    );
    assert_eq!(parse_hub_file(b"not-json"), None);
}

#[test]
fn parses_cli_version_and_compares_semver() {
    assert_eq!(parse_cli_version("crossagents 0.6.1\n"), Some("0.6.1".to_owned()));
    assert_eq!(
        parse_cli_version("crossagents 0.6.1-rc.1"),
        Some("0.6.1-rc.1".to_owned())
    );
    assert_eq!(parse_cli_version("other 0.6.1"), None);
    assert_eq!(parse_cli_version("crossagents v0.6.1"), None);

    assert!(is_older_version("0.5.3", "0.6.1"));
    assert!(is_older_version("0.9.0", "0.10.0"));
    assert!(!is_older_version("0.6.1", "0.6.1"));
    assert!(!is_older_version("0.6.2", "0.6.1"));
    assert!(!is_older_version("junk", "0.6.1"));

    assert!(is_update_available(Some("0.5.3"), Some("0.6.1")));
    assert!(!is_update_available(Some("0.6.1"), Some("0.6.1")));
    assert!(!is_update_available(None, Some("0.6.1")));
    assert!(!is_update_available(Some("0.5.3"), None));
}

#[test]
fn prune_old_versions_removes_only_other_semver_dirs() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();
    for dir in ["0.5.3", "0.6.0", "0.6.1", "custom"] {
        fs::create_dir_all(base.join(dir)).unwrap();
        fs::write(base.join(dir).join("marker"), b"x").unwrap();
    }
    fs::write(base.join("0.5.2"), b"file").unwrap();

    prune_old_versions(base, "0.6.1");

    assert!(!base.join("0.5.3").exists());
    assert!(!base.join("0.6.0").exists());
    assert!(base.join("0.6.1").is_dir());
    assert!(base.join("custom").is_dir());
    assert!(base.join("0.5.2").is_file());
}

#[test]
fn formats_cli_failure_preferring_stderr_then_stdout_then_code() {
    assert_eq!(
        format_cli_failure_parts("启动本机 Hub", b"  db too new\n", b"ignored", Some(1)),
        "db too new"
    );
    assert_eq!(
        format_cli_failure_parts("启动本机 Hub", b"   ", b"port in use\n", Some(1)),
        "port in use"
    );
    assert_eq!(
        format_cli_failure_parts("启动本机 Hub", b"", b"", Some(42)),
        "启动本机 Hub失败（退出码 42）"
    );
    assert_eq!(
        format_cli_failure_parts("启动本机 Hub", b"", b"", None),
        "启动本机 Hub失败（进程异常终止）"
    );
}

#[test]
fn should_replace_colliding_device_checks_os_offline_and_stale_id() {
    let now = time::OffsetDateTime::parse(
        "2026-12-02T12:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();

    assert!(should_replace_colliding_device(
        &device("d1", "MacBook", Some("macos"), None),
        "macos",
        None,
        now,
    ));
    assert!(should_replace_colliding_device(
        &device("d2", "MacBook", Some("macos"), Some("2026-12-02T11:58:00Z")),
        "macos",
        None,
        now,
    ));
    assert!(!should_replace_colliding_device(
        &device("d3", "MacBook", Some("macos"), Some("2026-12-02T11:59:00Z")),
        "macos",
        None,
        now,
    ));
    assert!(!should_replace_colliding_device(
        &device("d4", "MacBook", Some("macos"), Some("2026-12-02T11:59:45Z")),
        "macos",
        None,
        now,
    ));
    assert!(!should_replace_colliding_device(
        &device("d5", "MacBook", Some("ios"), Some("2026-12-02T11:00:00Z")),
        "macos",
        None,
        now,
    ));
    assert!(!should_replace_colliding_device(
        &device("d6", "MacBook", None, None),
        "macos",
        None,
        now,
    ));
    assert!(should_replace_colliding_device(
        &device("d-stale", "MacBook", Some("macos"), Some("2026-12-02T11:59:55Z")),
        "macos",
        Some("d-stale"),
        now,
    ));

    let mut revoked = device("d7", "MacBook", Some("macos"), None);
    revoked.revoked_at = Some("2026-12-02T11:50:00Z".to_owned());
    assert!(!should_replace_colliding_device(&revoked, "macos", Some("d7"), now));

    let list = vec![revoked, device("d-active", "  My-Mac ", Some("macos"), None)];
    assert_eq!(
        find_colliding_device(&list, "my-mac").map(|d| d.id.as_str()),
        Some("d-active")
    );
}

#[derive(Clone)]
struct MockLocalHub {
    master_token: String,
    valid_device_token: String,
    devices: Arc<Mutex<Vec<Value>>>,
    delete_hits: Arc<AtomicUsize>,
    issue_hits: Arc<AtomicUsize>,
}

#[test]
fn integration_probe_and_conflict_recovery_against_local_hub_server() {
    block_on(async {
        let my_os = client_os();
        let state = MockLocalHub {
            master_token: "master-tok".to_owned(),
            valid_device_token: "cad_valid_123456".to_owned(),
            devices: Arc::new(Mutex::new(vec![json!({
                "id": "dev-old-offline",
                "name": "OfficeMac",
                "os": my_os,
                "last_seen_at": "2020-01-01T00:00:00Z"
            })])),
            delete_hits: Arc::new(AtomicUsize::new(0)),
            issue_hits: Arc::new(AtomicUsize::new(0)),
        };

        async fn get_info(
            AxumState(st): AxumState<MockLocalHub>,
            headers: HeaderMap,
        ) -> (AxumStatusCode, Json<Value>) {
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
            if auth == Some(format!("Bearer {}", st.valid_device_token).as_str()) {
                (
                    AxumStatusCode::OK,
                    Json(json!({
                        "hub_id": "hub-local-test",
                        "version": "0.6.1",
                        "machine": { "os": "macos", "hostname": "OfficeMac.local" }
                    })),
                )
            } else {
                (
                    AxumStatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "unauthorized" })),
                )
            }
        }

        async fn list_devices(
            AxumState(st): AxumState<MockLocalHub>,
            headers: HeaderMap,
        ) -> (AxumStatusCode, Json<Value>) {
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
            if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                return (
                    AxumStatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "unauthorized" })),
                );
            }
            let list = st.devices.lock().unwrap().clone();
            (AxumStatusCode::OK, Json(json!({ "devices": list })))
        }

        async fn create_device(
            AxumState(st): AxumState<MockLocalHub>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> (AxumStatusCode, Json<Value>) {
            st.issue_hits.fetch_add(1, Ordering::SeqCst);
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
            if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                return (
                    AxumStatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "unauthorized" })),
                );
            }
            let name = body["name"].as_str().unwrap_or_default().trim().to_owned();
            let mut devices = st.devices.lock().unwrap();
            if devices.iter().any(|d| {
                d["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&name))
            }) {
                return (
                    AxumStatusCode::CONFLICT,
                    Json(json!({ "error": { "code": "conflict", "message": "already exists" } })),
                );
            }
            let created = json!({ "id": "dev-fresh", "name": name });
            devices.push(created.clone());
            (
                AxumStatusCode::OK,
                Json(json!({ "device": created, "token": "cad_fresh_token_12345" })),
            )
        }

        async fn delete_device(
            AxumState(st): AxumState<MockLocalHub>,
            headers: HeaderMap,
            AxumPath(id): AxumPath<String>,
        ) -> AxumStatusCode {
            st.delete_hits.fetch_add(1, Ordering::SeqCst);
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
            if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                return AxumStatusCode::UNAUTHORIZED;
            }
            let mut devices = st.devices.lock().unwrap();
            let before = devices.len();
            devices.retain(|d| d["id"].as_str() != Some(id.as_str()));
            if devices.len() < before {
                AxumStatusCode::OK
            } else {
                AxumStatusCode::NOT_FOUND
            }
        }

        let app = Router::new()
            .route("/v1/info", get(get_info))
            .route("/v1/devices", get(list_devices).post(create_device))
            .route("/v1/devices/{id}", delete(delete_device))
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tauri::async_runtime::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let url = format!("http://127.0.0.1:{port}");
        let client = test_client();

        let valid = probe_device_token(&client, &url, "cad_valid_123456")
            .await
            .unwrap();
        assert_eq!(
            valid.as_ref().and_then(|i| i.hub_id.as_deref()),
            Some("hub-local-test")
        );
        assert_eq!(state.issue_hits.load(Ordering::SeqCst), 0);

        assert!(
            probe_device_token(&client, &url, "cad_revoked")
                .await
                .unwrap()
                .is_none()
        );

        let initial = issue_local_device(&client, &url, "master-tok", "OfficeMac")
            .await
            .unwrap();
        assert_eq!(initial.status(), StatusCode::CONFLICT);
        let recovered =
            recover_conflict_and_reissue(&client, &url, "master-tok", "OfficeMac", None)
                .await
                .unwrap();
        assert_eq!(recovered.status(), StatusCode::OK);
        let issued: IssuedPayload = recovered.json().await.unwrap();
        assert_eq!(issued.device.id, "dev-fresh");
        assert_eq!(state.delete_hits.load(Ordering::SeqCst), 1);

        let now_rfc3339 = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        *state.devices.lock().unwrap() = vec![json!({
            "id": "dev-live",
            "name": "OfficeMac",
            "os": my_os,
            "last_seen_at": now_rfc3339
        })];
        let err = recover_conflict_and_reissue(&client, &url, "master-tok", "OfficeMac", None)
            .await
            .unwrap_err();
        assert!(err.contains("同名在线客户端「OfficeMac」"), "{err}");
        assert_eq!(state.delete_hits.load(Ordering::SeqCst), 1);

        handle.abort();
    });
}
