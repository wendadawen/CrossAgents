use super::scan::SMALL_FILE;
use super::*;

fn jwt(claims: Value) -> String {
    let enc = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
    format!(
        "{}.{}.sig",
        enc(&serde_json::json!({ "alg": "none" })),
        enc(&claims)
    )
}

/// A fake `CODEX_HOME`: a ChatGPT login and two sessions (one by CrossAgents).
pub fn fixture(expired: bool) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let exp = Utc::now().timestamp() + if expired { -60 } else { 3600 };
    let auth = serde_json::json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": jwt(serde_json::json!({
                "email": "someone@example.com",
                "https://api.openai.com/auth": {
                    "chatgpt_plan_type": "plus",
                    "chatgpt_subscription_active_until": "2027-01-01T00:00:00Z"
                }
            })),
            "access_token": jwt(serde_json::json!({ "exp": exp })),
            "refresh_token": "secret-refresh",
            "account_id": "acct-1"
        }
    });
    std::fs::write(home.path().join("auth.json"), auth.to_string()).unwrap();
    let day = home.path().join("sessions/2026/10/21");
    std::fs::create_dir_all(&day).unwrap();
    let session = |id: &str,
                   ts: &str,
                   originator: &str,
                   model: &str,
                   input: u64,
                   cached: u64| {
        [
            serde_json::json!({ "timestamp": ts, "type": "session_meta", "payload": { "id": id, "timestamp": ts, "originator": originator } }),
            serde_json::json!({ "timestamp": ts, "type": "response_item", "payload": { "type": "message", "content": "token_count is not here" } }),
            serde_json::json!({ "timestamp": ts, "type": "turn_context", "payload": { "model": model } }),
            serde_json::json!({ "timestamp": ts, "type": "event_msg", "payload": { "type": "token_count",
                "info": { "total_token_usage": { "input_tokens": input, "cached_input_tokens": cached, "output_tokens": 10, "reasoning_output_tokens": 4 } },
                "rate_limits": { "primary": { "used_percent": 12.5, "window_minutes": 300, "resets_at": 1800000000 },
                                 "credits": { "has_credits": true, "unlimited": false, "balance": "42.0" },
                                 "plan_type": "plus", "rate_limit_reached_type": null } } }),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
    };
    std::fs::write(
        day.join("rollout-a.jsonl"),
        session(
            "s-own",
            "2026-10-21T01:00:00Z",
            "codex_cli_rs",
            "gpt-6-astra",
            1000,
            200,
        ),
    )
    .unwrap();
    std::fs::write(
        day.join("rollout-b.jsonl"),
        session(
            "s-ca",
            "2026-10-21T02:00:00Z",
            "crossagents",
            "gpt-5.6-luna",
            500,
            400,
        ),
    )
    .unwrap();
    home
}

fn account(home: &Path) -> Account {
    Account {
        api: None,
        egress: None,
        proxy: None,
        id: "codex-main".into(),
        provider: "codex".into(),
        label: "main".into(),
        home: home.to_path_buf(),
        created_at: Utc::now(),
    }
}

fn relay(home: &Path) -> Account {
    Account {
        api: Some(crossagents_core::AccountApi {
            base_url: "https://relay.example.com/v1".into(),
            key_hint: Some("cdef".into()),
            models: vec!["relay-gpt".into()],
        }),
        id: "codex-relay".into(),
        ..account(home)
    }
}

#[tokio::test]
async fn a_relay_account_gets_its_endpoint_and_key_in_the_environment_only() {
    let home = tempfile::tempdir().unwrap();
    let key = "sk-relay-test-0123456789abcdef";
    crossagents_core::write_api_key(home.path(), key).unwrap();
    let provider = CodexAccounts::default();
    let acct = relay(home.path());

    let env = provider.agent_env(&acct);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("CODEX_HOME"), Some(home.path().display().to_string().as_str()));
    assert_eq!(get(crossagents_core::RELAY_BASE_URL_ENV), Some("https://relay.example.com/v1"));
    assert_eq!(get(crossagents_core::RELAY_KEY_ENV), Some(key));
    // Not Codex's own OPENAI_* either: the custom provider names its own variable.
    assert!(!env.iter().any(|(k, _)| k.starts_with("OPENAI_")));

    // No command this provider hands out carries the key, and the account JSON does not.
    let login = provider.login_command(&acct);
    assert!(!login.command.iter().any(|a| a.contains(key)));
    assert!(!login.env.values().any(|v| v.contains(key)));
    assert!(!serde_json::to_string(&acct).unwrap().contains(key));

    // Logged in is the key being set; no plan, no quota, and the note says so. Nothing
    // is asked of any server.
    let status = provider.status(&acct).await;
    assert!(status.logged_in);
    assert_eq!(status.auth_mode.as_deref(), Some("api_key"));
    assert!(status.plan.is_none() && status.rate_limits.is_empty() && status.credits.is_none());
    assert!(status.note.as_deref().unwrap().contains("没有套餐和额度"));
    assert!(!serde_json::to_string(&status).unwrap().contains(key));
    assert!(provider.manual_login(&acct).is_some());
    // The models are the ones the person listed, not a cache of ChatGPT's.
    let models = provider.models(&acct).await;
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["relay-gpt"]);

    crossagents_core::remove_api_key(home.path());
    assert!(!provider.status(&acct).await.logged_in);
    assert!(!provider.agent_env(&acct).iter().any(|(k, _)| k == crossagents_core::RELAY_KEY_ENV));
}

#[test]
fn every_account_has_its_own_codex_home() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        CodexAccounts::default().agent_env(&account(home.path())),
        [("CODEX_HOME".to_owned(), home.path().display().to_string())]
    );
}

#[tokio::test]
async fn reads_sessions_newest_first_and_caches() {
    let home = fixture(false);
    let provider = CodexAccounts::default();
    let sessions = provider.sessions(&account(home.path())).await.unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "s-ca");
    assert_eq!(sessions[0].originator.as_deref(), Some("crossagents"));
    assert_eq!(sessions[0].model.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(sessions[0].totals.cached_input_tokens, 400);
    assert_eq!(sessions[1].totals.input_tokens, 1000);
    // Second call is served from the cache and gives the same answer.
    assert_eq!(
        provider.sessions(&account(home.path())).await.unwrap(),
        sessions
    );
}

#[tokio::test]
async fn expired_login_falls_back_to_snapshot_without_network() {
    let home = fixture(true);
    // An unreachable URL proves the expired token is never sent.
    let provider = CodexAccounts::with_usage_url("http://127.0.0.1:1/never");
    let status = provider.status(&account(home.path())).await;
    assert!(status.logged_in);
    assert_eq!(status.email.as_deref(), Some("s***@example.com"));
    assert_eq!(status.plan.as_deref(), Some("plus"));
    assert_eq!(status.source, Some(DataSource::Snapshot));
    assert_eq!(status.rate_limits[0].used_percent, 12.5);
    assert_eq!(status.rate_limits[0].window_seconds, Some(18000));
    assert_eq!(
        status.credits.as_ref().unwrap().balance.as_deref(),
        Some("42.0")
    );
    assert!(status.note.as_deref().unwrap().contains("expired"));
    let json = serde_json::to_string(&status).unwrap();
    assert!(
        !json.contains("secret") && !json.contains("someone@"),
        "{json}"
    );
}

/// Serves one canned HTTP response and hands back the request it received.
async fn fake_usage_server(body: Value) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/usage", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = vec![0; 8192];
        let n = socket.read(&mut buf).await.unwrap();
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).to_lowercase()
    });
    (url, task)
}

#[tokio::test]
async fn live_status_uses_the_usage_endpoint() {
    let home = fixture(false);
    let (url, request) = fake_usage_server(serde_json::json!({
        "plan_type": "pro",
        "rate_limit": {
            "limit_reached": false,
            "primary_window": { "used_percent": 30, "limit_window_seconds": 18000, "reset_at": 1800000000 },
            "secondary_window": { "used_percent": 7, "limit_window_seconds": 604800, "reset_at": 1800500000 }
        },
        "credits": { "has_credits": true, "unlimited": false, "balance": "9.5" }
    }))
    .await;
    let provider = CodexAccounts::with_usage_url(url);
    let status = provider.status(&account(home.path())).await;
    let request = request.await.unwrap();
    assert!(request.contains("authorization: bearer "), "{request}");
    assert!(request.contains("chatgpt-account-id: acct-1"), "{request}");

    assert_eq!(status.source, Some(DataSource::Live));
    assert_eq!(status.plan.as_deref(), Some("pro"));
    let names: Vec<_> = status.rate_limits.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["primary", "secondary"]);
    assert_eq!(status.rate_limits[1].window_seconds, Some(604800));
    assert_eq!(status.credits.unwrap().balance.as_deref(), Some("9.5"));
    assert!(status.note.is_none());
    // Cached: a second call does not hit the (now closed) server.
    let again = provider.status(&account(home.path())).await;
    assert_eq!(again.source, Some(DataSource::Live));
}

#[test]
fn times_every_request_from_the_running_token_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-two.jsonl");
    let report = |ts: &str, input: u64, cached: u64, out: u64| {
        serde_json::json!({ "timestamp": ts, "type": "event_msg", "payload": {
            "type": "token_count", "info": { "total_token_usage": {
                "input_tokens": input, "cached_input_tokens": cached, "output_tokens": out } } } })
        .to_string()
    };
    let text = [
        serde_json::json!({ "timestamp": "2026-10-21T23:59:00Z", "type": "session_meta",
            "payload": { "id": "two", "timestamp": "2026-10-21T23:59:00Z", "originator": "codex_cli_rs" } })
        .to_string(),
        serde_json::json!({ "type": "turn_context", "payload": { "model": "gpt-5" } }).to_string(),
        report("2026-10-21T23:59:30Z", 100, 60, 10),
        report("2026-10-22T00:01:00Z", 300, 200, 25),
    ]
    .join("\n");
    std::fs::write(&path, text).unwrap();

    let usage = scan_requests(&path).unwrap();
    assert_eq!(usage.session_id, "two");
    assert_eq!(usage.totals.input_tokens, 300);
    // Two reports: the second one's step is its own request (200 in, 100 cached, 15 out).
    assert_eq!(usage.requests.len(), 2);
    assert_eq!(usage.requests[0].totals.input_tokens, 100);
    assert_eq!(usage.requests[0].totals.cached_input_tokens, 60);
    assert_eq!(usage.requests[1].totals.input_tokens, 200);
    assert_eq!(usage.requests[1].totals.cached_input_tokens, 140);
    assert_eq!(usage.requests[1].totals.output_tokens, 15);
    assert_eq!(
        usage.requests[1].at.to_rfc3339(),
        "2026-10-22T00:01:00+00:00"
    );
    assert_eq!(usage.requests[1].model.as_deref(), Some("gpt-5"));
}

#[test]
fn big_logs_are_read_at_head_and_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-big.jsonl");
    let line = |v: Value| v.to_string() + "\n";
    let mut text = line(
        serde_json::json!({ "timestamp": "2026-10-21T00:00:00Z", "type": "session_meta",
        "payload": { "id": "big", "timestamp": "2026-10-21T00:00:00Z", "originator": "codex_cli_rs" } }),
    );
    text += &line(
        serde_json::json!({ "timestamp": "t", "type": "turn_context", "payload": { "model": "first" } }),
    );
    let count = |input: u64| {
        line(
            serde_json::json!({ "timestamp": "2026-10-21T00:00:01Z", "type": "event_msg",
        "payload": { "type": "token_count", "info": { "total_token_usage": { "input_tokens": input, "cached_input_tokens": 1 } } } }),
        )
    };
    text += &count(1);
    // ~6 MB of conversation in between, more than SMALL_FILE.
    let filler = line(
        serde_json::json!({ "type": "response_item", "payload": { "type": "message", "content": "x".repeat(1000) } }),
    );
    while (text.len() as u64) < SMALL_FILE + (1 << 20) {
        text += &filler;
    }
    text += &line(
        serde_json::json!({ "timestamp": "t", "type": "turn_context", "payload": { "model": "last" } }),
    );
    text += &count(99);
    std::fs::write(&path, text).unwrap();

    let usage = scan_file(&path).usage.unwrap();
    assert_eq!(usage.session_id, "big");
    assert_eq!(usage.totals.input_tokens, 99);
    assert_eq!(usage.model.as_deref(), Some("last"));
}

#[tokio::test]
async fn lists_visible_models_by_priority() {
    let home = fixture(false);
    let cache = serde_json::json!({ "models": [
        { "slug": "old", "display_name": "Old", "visibility": "list", "priority": 9,
          "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "high" }] },
        { "slug": "hidden", "visibility": "hide", "priority": 1 },
        { "slug": "best", "display_name": "Best", "description": "strong", "visibility": "list", "priority": 2, "context_window": 1000,
          "supported_reasoning_levels": [
              { "effort": "low" }, { "effort": "medium" }, { "effort": "high" },
              { "effort": "xhigh" }, { "effort": "max" }, { "effort": "ultra" }
          ],
          "service_tiers": [
              { "id": "priority", "name": "Fast", "description": "2x speed" },
              { "id": "ultrafast", "name": "Ultrafast", "description": "latency-sensitive" }
          ] },
        { "slug": "legacy", "display_name": "Legacy", "visibility": "list", "priority": 10 }
    ]});
    std::fs::write(home.path().join("models_cache.json"), cache.to_string()).unwrap();
    let models = CodexAccounts::default().models(&account(home.path())).await;
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["best", "old", "legacy"]);
    assert_eq!(models[0].context_window, Some(1000));
    assert_eq!(
        models[0].efforts,
        Some(vec![
            "low".into(),
            "medium".into(),
            "high".into(),
            "xhigh".into(),
            "max".into(),
            "ultra".into(),
        ])
    );
    assert_eq!(models[1].efforts, Some(vec!["low".into(), "high".into()]));
    assert_eq!(models[2].efforts, None);
    // The speed tiers a model lists are carried with their own names; the others have none.
    let speeds: Vec<_> = models[0]
        .speeds
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(speeds, [("priority", "Fast"), ("ultrafast", "Ultrafast")]);
    assert!(models[1].speeds.is_empty() && models[2].speeds.is_empty());
}

#[tokio::test]
async fn missing_login_is_reported() {
    let home = tempfile::tempdir().unwrap();
    let status = CodexAccounts::default().status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert!(status.note.unwrap().contains("not logged in"));
}

#[tokio::test]
async fn relay_account_with_empty_models_auto_discovers_via_v1_models() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).await;
        let body = r#"{"data":[{"id":"gpt-5.2"},{"id":"claude-sonnet-4-5"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
    });

    let home = tempfile::tempdir().unwrap();
    crossagents_core::write_api_key(home.path(), "sk-test-codex-relay").unwrap();
    let acct = Account {
        api: Some(crossagents_core::AccountApi {
            base_url: format!("http://{addr}/v1"),
            key_hint: Some("elay".into()),
            models: vec![],
        }),
        ..account(home.path())
    };
    let provider = CodexAccounts::default();
    let models = provider.models(&acct).await;
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["gpt-5.2", "claude-sonnet-4-5"]
    );
    // Served from cache on second call.
    assert_eq!(provider.models(&acct).await.len(), 2);
}
