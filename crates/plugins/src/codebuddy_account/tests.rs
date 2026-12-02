use super::parse::NO_QUOTA;
use super::*;
use chrono::{DateTime, Utc};
use serde_json::json;

#[test]
fn counts_each_model_call_once_from_transcripts() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("projects").join("c-w");
    std::fs::create_dir_all(&dir).unwrap();
    let line = |kind: &str, call: &str, prompt: u64, out: u64| {
        json!({ "type": kind, "timestamp": 1792711297756_i64, "providerData": {
            "model": "hy4-preview", "messageId": call, "agent": "cli", "rawUsage": {
                "prompt_tokens": prompt, "completion_tokens": out, "credit": 1.25,
                "prompt_tokens_details": { "cached_tokens": 100 },
                "completion_tokens_details": { "reasoning_tokens": 2 } } } })
        .to_string()
    };
    let text = [
        r#"{"id":"u1","type":"message","role":"user","timestamp":1792711290000}"#.to_owned(),
        line("reasoning", "c1", 1000, 30),
        line("function_call", "c1", 1000, 30),
        line("message", "c2", 1200, 5),
    ]
    .join("\n");
    std::fs::write(dir.join("s1.jsonl"), text).unwrap();
    std::fs::write(dir.join("empty.jsonl"), "{\"type\":\"message\"}\n").unwrap();

    assert_eq!(project_transcript_files(home.path()).len(), 2);
    let usage = scan_transcript(&dir.join("s1.jsonl")).unwrap();
    assert_eq!(usage.session_id, "s1");
    assert_eq!(usage.model.as_deref(), Some("hy4-preview"));
    assert_eq!(
        usage.started_at,
        DateTime::from_timestamp_millis(1792711290000).unwrap()
    );
    assert_eq!(usage.totals.input_tokens, 2200);
    assert_eq!(usage.totals.cached_input_tokens, 200);
    assert_eq!(usage.totals.output_tokens, 35);
    assert_eq!(usage.totals.reasoning_output_tokens, 4);
    // Two calls, each counted once.
    assert!((usage.totals.credits - 2.5).abs() < 1e-9);
    // Each call is one timed request.
    assert_eq!(usage.requests.len(), 2);
    assert!(
        usage
            .requests
            .iter()
            .all(|r| r.model.as_deref() == Some("hy4-preview"))
    );
    let outputs: u64 = usage.requests.iter().map(|r| r.totals.output_tokens).sum();
    assert_eq!(outputs, 35);
    assert!(scan_transcript(&dir.join("empty.jsonl")).is_none());
}

#[test]
fn credits_left_come_from_the_billing_summary() {
    let summary = json!({
        "SubscriptionPackageName": "体验版",
        "IsPaidUser": false,
        "TotalCredits": "2866.00000000999999999999",
        "Packages": [ { "PackageCode": "TCACA_code_008", "CycleTotalCapacity": "500",
            "CycleRemainCapacity": "466.00000001", "CycleUsedCapacity": "33.99999999" } ],
        "CreditGroups": [
            { "Kind": "plan_base", "Name": "套餐基础积分", "CycleTotalCapacity": "500",
              "CycleRemainCapacity": "466.00000001", "CycleUsedCapacity": "33.99999999" },
            { "Kind": "addon", "Name": "购买积分", "CycleTotalCapacity": "0",
              "CycleRemainCapacity": "0", "CycleUsedCapacity": "0" },
            { "Kind": "benefit", "Name": "平台奖励积分", "CycleTotalCapacity": "2400",
              "CycleRemainCapacity": "2400", "CycleUsedCapacity": "0" },
        ],
    });
    let mut status = AccountStatus {
        logged_in: true,
        auth_mode: Some("personal".into()),
        note: Some(NO_QUOTA.into()),
        ..crate::account_common::blank_account_status()
    };
    read_summary(&mut status, &summary);
    assert_eq!(status.plan.as_deref(), Some("体验版"));
    assert!(status.note.is_none());
    assert!(!status.limit_reached);
    // Groups with nothing in them are left out.
    let names: Vec<_> = status.rate_limits.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["套餐基础积分", "平台奖励积分"]);
    let base = &status.rate_limits[0];
    assert_eq!((base.remaining, base.total), (Some(466.0), Some(500.0)));
    assert!((base.used_percent - 6.8).abs() < 0.01);

    // Without groups, each package is its own window.
    let mut packages_only = status.clone();
    read_summary(
        &mut packages_only,
        &json!({ "Packages": summary["Packages"], "TotalCredits": "0" }),
    );
    assert_eq!(packages_only.rate_limits[0].name, "TCACA_code_008");
    assert!(packages_only.limit_reached);
}

#[test]
fn multipliers_come_from_the_cached_model_list_of_the_user() {
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("local_storage");
    std::fs::create_dir_all(&cache).unwrap();
    let entry = |user: &str, rate: &str| {
        json!({ "userId": user, "data": { "models": [
            { "id": "glm-5.3", "credits": rate },
            { "id": "hunyuan-image-alpha", "credits": "" },
        ] } })
    };
    std::fs::write(
        cache.join("entry_a.info"),
        json!([entry("me", "x0.69 credits"), entry("other", "x9 credits")]).to_string(),
    )
    .unwrap();
    std::fs::write(cache.join("entry_b.info"), "not json").unwrap();
    std::fs::write(
        cache.join("entry_c.info"),
        json!({ "productFeatures": {} }).to_string(),
    )
    .unwrap();
    let cached = |uid| crossagents_drivers::codebuddy_native::cached_models(home.path(), Some(uid));
    let rates = multipliers(&cached("me"));
    assert_eq!(rates.get("glm-5.3"), Some(&0.69));
    assert!(!rates.contains_key("hunyuan-image-alpha"));
    assert!(multipliers(&cached("nobody")).is_empty());
}

#[test]
fn login_state_and_models_come_from_initialize() {
    let blank = crate::account_common::blank_account_status;
    let init = json!({
        "account": { "uid": "u", "type": "personal", "token": "secret" },
        "currentModelId": "hy3",
        "models": [ { "id": "hy4-preview", "name": "Hy4 preview" }, { "id": "hy3", "name": "Hy3" } ],
    });
    let mut status = blank();
    read_initialize(&mut status, &init, false);
    assert!(status.logged_in);
    assert_eq!(status.auth_mode.as_deref(), Some("personal"));
    assert!(!format!("{status:?}").contains("secret"));
    let models = models_of(&init);
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["hy3", "hy4-preview"]
    );
    assert_eq!(models[1].name, "Hy4 preview");

    let mut signed_out = blank();
    read_initialize(&mut signed_out, &json!({ "account": null }), false);
    assert!(!signed_out.logged_in);
    assert_eq!(signed_out.note.as_deref(), Some("not logged in"));

    let enterprise_init = json!({
        "account": {
            "uid": "u-ent",
            "type": "ultimate",
            "userName": "alice",
            "enterpriseName": "Acme",
            "token": "secret"
        },
        "models": []
    });
    let mut ent_status = blank();
    let ent = read_initialize(&mut ent_status, &enterprise_init, false);
    assert_eq!(ent.as_deref(), Some("Acme"));
    assert_eq!(ent_status.email.as_deref(), Some("alice · Acme"));
    assert_eq!(
        ent_status.plan.as_deref(),
        Some("企业版（Acme）· ultimate")
    );
    read_summary(&mut ent_status, &json!({ "Packages": [], "CreditGroups": [] }));
    apply_enterprise_quota_note(&mut ent_status, ent.as_deref());
    assert_eq!(
        ent_status.plan.as_deref(),
        Some("企业版（Acme）· ultimate")
    );
    assert_eq!(
        ent_status.note.as_deref(),
        Some("企业版（Acme）统一配额，无个人积分包")
    );
}

#[test]
fn the_default_directory_keeps_codebuddy_config_dir_unset() {
    let accounts = CodebuddyAccounts::new(None);
    let account = |home: PathBuf| Account {
        api: None,
        egress: None,
        proxy: None,
        id: "codebuddy".into(),
        provider: "codebuddy".into(),
        label: String::new(),
        home,
        created_at: Utc::now(),
    };
    if let Some(default) = accounts.default_home() {
        assert!(accounts.agent_env(&account(default)).is_empty());
    }
    let other = account(PathBuf::from("/accounts/codebuddy-work"));
    assert_eq!(
        accounts.agent_env(&other),
        [(
            "CODEBUDDY_CONFIG_DIR".to_owned(),
            other.home.display().to_string()
        )]
    );
    assert!(accounts.manual_login(&other).is_none());
    let login = accounts.login_command(&other);
    let page = login.serves.expect("a login page");
    let port = login
        .command
        .iter()
        .skip_while(|a| *a != "--port")
        .nth(1)
        .expect("a port");
    assert_eq!(page, format!("http://localhost:{port}/"));
    assert!(
        login
            .command
            .starts_with(&["codebuddy".to_owned(), "--serve".to_owned()])
    );
    assert_eq!(
        login.env.get("CODEBUDDY_CONFIG_DIR"),
        Some(&other.home.display().to_string())
    );
}

#[tokio::test]
async fn an_unknown_login_is_not_cached() {
    let home = tempfile::tempdir().unwrap();
    let provider = CodebuddyAccounts::new(Some(vec!["/nonexistent/codebuddy-for-test".into()]));
    let acct = Account {
        id: "codebuddy".into(),
        provider: "codebuddy".into(),
        label: String::new(),
        home: home.path().to_path_buf(),
        api: None,
        egress: None,
        proxy: None,
        created_at: Utc::now(),
    };
    let status = provider.status(&acct).await;
    assert!(status.login_unknown);
    assert!(
        !provider.live.contains(&acct),
        "a failed probe must be asked again, not served for a minute"
    );
}
