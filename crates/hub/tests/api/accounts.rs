//! Account API contracts use the actual Hub, HTTP and SQLite, with no agent process.

use super::TestHub;
use serde_json::{Value, json};

#[tokio::test]
async fn a_relay_account_keeps_its_key_out_of_everything_the_api_shows() {
    let t = TestHub::start_with_registered_mock().await;
    let key = "sk-relay-test-0123456789abcdef";
    let response = t
        .post_expect(
            "/v1/accounts",
            json!({
                "id": "claude-relay", "provider": "claude",
                "api": { "base_url": "https://relay.example.com/anthropic/", "key": key,
                         "models": ["relay-opus", "relay-haiku"] }
            }),
            201,
        )
        .await;
    let raw = response.text().await.unwrap();
    assert!(!raw.contains(key) && !raw.contains("0123456789"), "{raw}");
    let account: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        account["api"]["base_url"],
        "https://relay.example.com/anthropic"
    );
    assert_eq!(account["api"]["key_hint"], "cdef");
    assert_eq!(
        account["api"]["models"],
        json!(["relay-opus", "relay-haiku"])
    );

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
        let shown = t.get(path).send().await.unwrap().text().await.unwrap();
        assert!(!shown.contains(key), "{path}: {shown}");
    }
    let events =
        serde_json::to_string(&t.hub.bus.store().events_since(0, 1000).await.unwrap()).unwrap();
    assert!(
        events.contains("claude-relay") && !events.contains(key),
        "{events}"
    );

    let status: Value = t.get_json("/v1/accounts/claude-relay/status").await;
    assert_eq!(status["logged_in"], true);
    assert_eq!(status["auth_mode"], "api_key");
    assert!(status["plan"].is_null() && status["rate_limits"] == json!([]));
    assert!(status["note"].as_str().unwrap().contains("没有套餐和额度"));
    let models: Value = t.get_json("/v1/accounts/claude-relay/models").await;
    let ids: Vec<&str> = models
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["relay-opus", "relay-haiku"]);

    // Leaving the key out of an update keeps it; a new one replaces it.
    let updated: Value = t
        .post_json(
            "/v1/accounts/claude-relay/update",
            json!({ "api": { "models": ["relay-opus"] } }),
        )
        .await;
    assert_eq!(updated["api"]["models"], json!(["relay-opus"]));
    assert_eq!(updated["api"]["key_hint"], "cdef");
    assert_eq!(crossagents_core::read_api_key(&home).as_deref(), Some(key));
    let updated: Value = t
        .post_json(
            "/v1/accounts/claude-relay/update",
            json!({ "api": { "key": "sk-relay-new-9876543210" } }),
        )
        .await;
    assert_eq!(updated["api"]["key_hint"], "3210");
    assert_eq!(
        crossagents_core::read_api_key(&home).as_deref(),
        Some("sk-relay-new-9876543210")
    );

    // A relay has no login, and only Claude and Codex have relays.
    assert_eq!(
        t.post("/v1/accounts/claude-relay/login")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let codebuddy = t
        .post("/v1/accounts")
        .json(&json!({ "id": "codebuddy-relay", "provider": "codebuddy",
                    "api": { "base_url": "https://relay.example.com", "key": key } }))
        .send()
        .await
        .unwrap();
    assert_eq!(codebuddy.status(), 409);
    // The old import endpoint is gone.
    assert_eq!(
        t.get("/v1/accounts/import").send().await.unwrap().status(),
        404
    );
    // Removing the account takes its key off the disk.
    assert_eq!(
        t.delete("/v1/accounts/claude-relay")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(crossagents_core::read_api_key(&home), None);
}

#[tokio::test]
async fn an_unregistered_provider_keeps_its_history_and_local_files() {
    let t = TestHub::start_with_registered_mock().await;
    let home = t._home.path().join("retired-provider");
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

    let quota: Value = t.get_json("/v1/quota").await;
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
    let stored: Value = t.get_json("/v1/accounts/retired-account").await;
    assert_eq!(stored["id"], account.id);
    assert_eq!(
        std::fs::read_to_string(&personal_file).unwrap(),
        "personal transcript"
    );

    assert_eq!(
        t.delete("/v1/accounts/retired-account")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        std::fs::read_to_string(&personal_file).unwrap(),
        "personal transcript"
    );
}

#[tokio::test]
async fn machine_login_vendors_say_so_and_refuse_a_second_account() {
    let t = TestHub::start_with_registered_mock().await;
    let plugins: Value = t.get_json("/v1/plugins").await;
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
            home: t._home.path().join("machine-cursor"),
            created_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    for (provider, vendor) in [("cursor", "Cursor"), ("codebuddy", "CodeBuddy")] {
        let response = t
            .post("/v1/accounts")
            .json(
                &json!({ "id": format!("{provider}-second"), "provider": provider,
                        "home": t._home.path().join("second").display().to_string() }),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 409, "{provider}");
        let body = response.text().await.unwrap();
        assert!(
            body.contains(&format!("{vendor} 只能用本机登录，不支持多账号")),
            "{body}"
        );
    }
    assert!(!t._home.path().join("second").exists());
}

#[tokio::test]
async fn new_account_gets_its_own_home() {
    let t = TestHub::start_with_registered_mock().await;
    let account: Value = t
        .post_json(
            "/v1/accounts",
            json!({ "id": "codex-work", "provider": "codex" }),
        )
        .await;
    let home = account["home"].as_str().unwrap();
    assert!(
        home.starts_with(&t.paths.home.display().to_string()),
        "{home}"
    );
    let status: Value = t.get_json("/v1/accounts/codex-work/status").await;
    assert_eq!(status["logged_in"], false);
    t.post_expect(
        "/v1/accounts",
        json!({ "id": "x", "provider": "nope" }),
        409,
    )
    .await;
}

#[tokio::test]
async fn unknown_plugin_is_rejected_and_plugins_are_listed() {
    let t = TestHub::start_with_registered_mock().await;
    t.post_expect(
        "/v1/agents",
        json!({ "name": "x", "plugin": "nope", "cwd": t._home.path().display().to_string() }),
        400,
    )
    .await;
    let plugins: Value = t.get_json("/v1/plugins").await;
    let names: Vec<&str> = plugins["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "antigravity",
            "claude",
            "codebuddy",
            "codex",
            "cursor",
            "mock",
        ]
    );
}
