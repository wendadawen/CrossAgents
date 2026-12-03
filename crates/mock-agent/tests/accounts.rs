//! Account management through the hub API, with a fake CODEX_HOME and usage server.

mod common;

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::TestHub;
use crossagents_api_types::EventKind;
use serde_json::{Value, json};

const ACCESS_TOKEN_MARK: &str = "very-secret-access";

#[tokio::test]
async fn a_relay_account_keeps_its_key_out_of_everything_the_api_shows() {
    let t = TestHub::start().await;
    let key = "sk-relay-test-0123456789abcdef";
    let response = t
        .post(
            "/v1/accounts",
            json!({
                "id": "claude-relay", "provider": "claude",
                "api": { "base_url": "https://relay.example.com/anthropic/", "key": key,
                         "models": ["relay-opus", "relay-haiku"] }
            }),
        )
        .await;
    assert_eq!(response.status(), 201);
    let raw = response.text().await.unwrap();
    assert!(!raw.contains(key) && !raw.contains("0123456789"), "{raw}");
    let account: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(account["api"]["base_url"], "https://relay.example.com/anthropic");
    assert_eq!(account["api"]["key_hint"], "cdef");
    assert_eq!(account["api"]["models"], json!(["relay-opus", "relay-haiku"]));

    // The key is on the hub machine, in a file only this user reads.
    let home = std::path::PathBuf::from(account["home"].as_str().unwrap());
    assert_eq!(crossagents_core::read_api_key(&home).as_deref(), Some(key));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.join(crossagents_core::API_KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Nothing the API or the event log says carries it.
    for path in [
        "/v1/accounts",
        "/v1/accounts/claude-relay",
        "/v1/accounts/claude-relay/status",
        "/v1/accounts/claude-relay/models",
        "/v1/quota",
    ] {
        let shown = t.get(path).await.text().await.unwrap();
        assert!(!shown.contains(key), "{path}: {shown}");
    }
    let events = serde_json::to_string(&t.hub.bus.store().events_since(0, 1000).await.unwrap()).unwrap();
    assert!(events.contains("claude-relay") && !events.contains(key), "{events}");

    let status: Value = t.get("/v1/accounts/claude-relay/status").await.json().await.unwrap();
    assert_eq!(status["logged_in"], true);
    assert_eq!(status["auth_mode"], "api_key");
    assert!(status["plan"].is_null() && status["rate_limits"] == json!([]));
    assert!(status["note"].as_str().unwrap().contains("没有套餐和额度"));
    let models: Value = t.get("/v1/accounts/claude-relay/models").await.json().await.unwrap();
    let ids: Vec<&str> = models.as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["relay-opus", "relay-haiku"]);

    // Leaving the key out of an update keeps it; a new one replaces it.
    let updated: Value = t
        .post(
            "/v1/accounts/claude-relay/update",
            json!({ "api": { "models": ["relay-opus"] } }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(updated["api"]["models"], json!(["relay-opus"]));
    assert_eq!(updated["api"]["key_hint"], "cdef");
    assert_eq!(crossagents_core::read_api_key(&home).as_deref(), Some(key));
    let updated: Value = t
        .post(
            "/v1/accounts/claude-relay/update",
            json!({ "api": { "key": "sk-relay-new-9876543210" } }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(updated["api"]["key_hint"], "3210");
    assert_eq!(crossagents_core::read_api_key(&home).as_deref(), Some("sk-relay-new-9876543210"));

    // A relay has no login, and only Claude and Codex have relays.
    assert_eq!(t.post("/v1/accounts/claude-relay/login", json!({})).await.status(), 409);
    let codebuddy = t
        .post(
            "/v1/accounts",
            json!({ "id": "codebuddy-relay", "provider": "codebuddy",
                    "api": { "base_url": "https://relay.example.com", "key": key } }),
        )
        .await;
    assert_eq!(codebuddy.status(), 409);
    // The old import endpoint is gone.
    assert_eq!(t.get("/v1/accounts/import").await.status(), 404);
    // Removing the account takes its key off the disk.
    assert_eq!(t.delete("/v1/accounts/claude-relay").await.status(), 204);
    assert_eq!(crossagents_core::read_api_key(&home), None);
}

#[tokio::test]
async fn an_unregistered_provider_keeps_its_history_and_local_files() {
    let t = TestHub::start().await;
    let home = t.home.path().join("retired-provider");
    std::fs::create_dir_all(&home).unwrap();
    let personal_file = home.join("transcript.jsonl");
    std::fs::write(&personal_file, "personal transcript").unwrap();
    let account = crossagents_core::Account {
        id: "retired-account".into(),
        provider: "retired-provider".into(),
        label: "old login".into(),
        home,
        api: None,
        egress: None,
        proxy: None,
        created_at: chrono::Utc::now(),
    };
    t.hub.bus.store().insert_account(&account).await.unwrap();

    let quota: Value = t.get("/v1/quota").await.json().await.unwrap();
    assert!(
        !quota["providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == &account.provider)
    );
    assert!(
        !quota["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["account"]["id"] == account.id)
    );
    let stored: Value = t.get("/v1/accounts/retired-account").await.json().await.unwrap();
    assert_eq!(stored["id"], account.id);
    assert_eq!(std::fs::read_to_string(&personal_file).unwrap(), "personal transcript");

    assert_eq!(t.delete("/v1/accounts/retired-account").await.status(), 204);
    assert_eq!(std::fs::read_to_string(&personal_file).unwrap(), "personal transcript");
}

#[tokio::test]
async fn machine_login_vendors_say_so_and_refuse_a_second_account() {
    let t = TestHub::start().await;
    let plugins: Value = t.get("/v1/plugins").await.json().await.unwrap();
    let multi = |name: &str| -> bool {
        plugins["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("no plugin {name}"))["multi_account"]
            .as_bool()
            .unwrap()
    };
    for name in ["claude", "codex"] {
        assert!(multi(name), "{name}");
    }
    for name in ["antigravity", "cursor", "codebuddy", "mock"] {
        assert!(!multi(name), "{name}");
    }
    // A second Cursor / CodeBuddy / Antigravity account is refused with the reason; so is a
    // login in a home of its own.
    t.hub
        .bus
        .store()
        .insert_account(&crossagents_core::Account {
            api: None,
            egress: None,
            proxy: None,
            id: "cursor".into(),
            provider: "cursor".into(),
            label: "本机登录".into(),
            home: t.home.path().join("machine-cursor"),
            created_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    for (provider, vendor) in [("cursor", "Cursor"), ("codebuddy", "CodeBuddy")] {
        let response = t
            .post(
                "/v1/accounts",
                json!({ "id": format!("{provider}-second"), "provider": provider,
                        "home": t.home.path().join("second").display().to_string() }),
            )
            .await;
        assert_eq!(response.status(), 409, "{provider}");
        let body = response.text().await.unwrap();
        assert!(body.contains(&format!("{vendor} 只能用本机登录，不支持多账号")), "{body}");
    }
    assert!(!t.home.path().join("second").exists());
}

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

    let resp = t
        .post(
            "/v1/accounts",
            json!({ "id": "codex-main", "provider": "codex", "home": home.path().display().to_string() }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());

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

    let models: Value = t
        .get("/v1/accounts/codex-main/models")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(models[0]["id"], "strong");

    // An agent bound to the account runs with its CODEX_HOME.
    let resp = t
        .post(
            "/v1/agents",
            json!({ "name": "cx", "plugin": "codex",
                    "cwd": t.home.path().display().to_string(), "config": { "account": "codex-main" } }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let cx: Value = resp.json().await.unwrap();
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
    let by_agent: Value = t
        .get("/v1/accounts/codex-main/usage?by=agent")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(by_agent["rows"][0]["key"], "cx");
    assert_eq!(by_agent["rows"][0]["totals"]["cached_input_tokens"], 750);
    assert_eq!(by_agent["total_cache_hit_rate"], 0.75);
    let by_model: Value = t
        .get("/v1/accounts/codex-main/usage?by=model")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(by_model["rows"][0]["key"], "cheap");

    // A codex account cannot run a mock agent.
    let resp = t
        .post(
            "/v1/agents",
            json!({ "name": "bad", "plugin": "mock",
                    "cwd": t.home.path().display().to_string(), "config": { "account": "codex-main" } }),
        )
        .await;
    assert_eq!(resp.status(), 409);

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

#[tokio::test]
async fn new_account_gets_its_own_home() {
    let t = TestHub::start().await;
    let account: Value = t
        .post(
            "/v1/accounts",
            json!({ "id": "codex-work", "provider": "codex" }),
        )
        .await
        .json()
        .await
        .unwrap();
    let home = account["home"].as_str().unwrap();
    assert!(
        home.starts_with(&t.paths.home.display().to_string()),
        "{home}"
    );
    let status: Value = t
        .get("/v1/accounts/codex-work/status")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(status["logged_in"], false);
    let resp = t
        .post("/v1/accounts", json!({ "id": "x", "provider": "nope" }))
        .await;
    assert_eq!(resp.status(), 409);
}
