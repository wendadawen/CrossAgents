use super::*;
use serde_json::json;
use std::path::Path;

fn account(home: &Path) -> Account {
    Account {
        api: None,
        egress: None,
        proxy: None,
        id: "cursor-work".into(),
        provider: "cursor".into(),
        label: String::new(),
        home: home.to_path_buf(),
        created_at: Utc::now(),
    }
}

#[test]
fn login_state_email_and_note_come_from_the_status_answer() {
    let signed_in = json!({
        "status": "authenticated",
        "isAuthenticated": true,
        "hasAccessToken": true,
        "hasRefreshToken": true,
        "userInfo": { "email": "zhang@gmail.com", "userId": "user-1", "teamName": "Team" }
    });
    let mut status = blank_account_status();
    read_status_json(&mut status, &signed_in);
    assert!(status.logged_in);
    assert_eq!(status.auth_mode.as_deref(), Some("cursor"));
    assert_eq!(status.email.as_deref(), Some("z***@gmail.com"));
    assert_eq!(status.source, Some(DataSource::Live));
    assert!(status.note.is_none());
    assert!(status.rate_limits.is_empty());

    // No profile: logged in, and the CLI's own words are kept.
    let mut unknown = blank_account_status();
    read_status_json(
        &mut unknown,
        &json!({ "isAuthenticated": true, "message": "Logged in (unable to fetch user details)" }),
    );
    assert!(unknown.logged_in);
    assert!(unknown.email.is_none());
    assert_eq!(
        unknown.note.as_deref(),
        Some("Logged in (unable to fetch user details)")
    );

    let mut out = blank_account_status();
    read_status_json(
        &mut out,
        &json!({ "status": "unauthenticated", "isAuthenticated": false, "message": "Not logged in" }),
    );
    assert!(!out.logged_in);
    assert!(out.auth_mode.is_none() && out.email.is_none());
    assert_eq!(out.note.as_deref(), Some("not logged in"));

    // A half login (no refresh token) is not signed in.
    let mut partial = blank_account_status();
    read_status_json(
        &mut partial,
        &json!({ "status": "partially-authenticated", "isAuthenticated": false }),
    );
    assert!(!partial.logged_in);
}

#[test]
fn models_come_from_the_cli_list_and_ignore_its_markings() {
    let text = "\u{1b}[2mAvailable models\u{1b}[22m\n\n\
        \u{1b}[36mauto\u{1b}[39m - Auto (default)\n\
        \u{1b}[32mgpt-5\u{1b}[39m\n\
        sonnet-4-thinking - Sonnet 4 Thinking (current)\n\
        \n\
        \u{1b}[2mTip: use --model <id> to switch.\u{1b}[22m\n";
    let models = models_of(text);
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["auto", "gpt-5", "sonnet-4-thinking"]
    );
    assert_eq!(models[0].name, "Auto");
    assert_eq!(models[1].name, "gpt-5");
    assert_eq!(models[2].name, "Sonnet 4 Thinking");
    assert!(models.iter().all(|m| m.credit_multiplier.is_none()));

    assert!(models_of("No models available for this account.").is_empty());
    assert!(models_of("").is_empty());
    assert!(models_of("Error: Authentication required.").is_empty());
}

#[tokio::test]
async fn a_missing_cli_is_reported_and_returns_no_fallback_models() {
    let home = tempfile::tempdir().unwrap();
    let provider = CursorAccounts::new(None);
    let status = provider.status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert!(status.note.unwrap().contains("not installed"));
    let models = provider.models(&account(home.path())).await;
    assert!(models.is_empty(), "{models:?}");
}

/// The endpoint sends epoch milliseconds and percentages as either JSON numbers or
/// numeric strings, and the cycle dates are only used when they make a sane window.
#[test]
fn the_period_usage_accepts_strings_and_numbers() {
    let value = json!({
        "billingCycleStart": "1730419200000",
        "billingCycleEnd": 1_733_011_200_000i64,
        "planUsage": {
            "totalPercentUsed": "42.5",
            "autoPercentUsed": 10,
            "apiPercentUsed": "7.25",
            "totalSpend": 1234
        }
    });
    let mut status = blank_account_status();
    apply_period_usage(&mut status, &value);

    assert_eq!(status.rate_limits.len(), 1);
    let main = &status.rate_limits[0];
    assert_eq!(main.name, "primary");
    assert_eq!(main.used_percent, 42.5);
    assert_eq!(main.window_seconds, Some(30 * 24 * 60 * 60));
    assert_eq!(
        main.resets_at.map(|at| at.timestamp_millis()),
        Some(1_733_011_200_000)
    );
    assert!(main.remaining.is_none() && main.total.is_none());
    assert!(!status.limit_reached);

    let ids: Vec<&str> = status.limits.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["all", "auto", "api"]);
    assert_eq!(status.limits[1].name.as_deref(), Some("Auto"));
    assert_eq!(status.limits[2].name.as_deref(), Some("API"));
    assert_eq!(status.limits[1].windows[0].used_percent, 10.0);
    assert_eq!(status.limits[2].windows[0].used_percent, 7.25);
    assert!(status.limits.iter().all(|g| !g.reached));
}

/// One full pool (API) is not the account at its limit; only the total pool is.
#[test]
fn one_full_pool_does_not_limit_the_account() {
    let mut status = blank_account_status();
    apply_period_usage(
        &mut status,
        &json!({
            "planUsage": {
                "totalPercentUsed": 71, "autoPercentUsed": 65, "apiPercentUsed": 100
            },
            "spendLimitUsage": {
                "individualUsed": 32, "individualLimit": 100,
                "pooledUsed": 94, "pooledLimit": 100
            }
        }),
    );
    assert!(!status.limit_reached);
    let reached: Vec<&str> = status
        .limits
        .iter()
        .filter(|g| g.reached)
        .map(|g| g.id.as_str())
        .collect();
    assert_eq!(reached, ["api"]);

    let mut full = blank_account_status();
    apply_period_usage(
        &mut full,
        &json!({ "planUsage": { "totalPercentUsed": 100, "apiPercentUsed": 20 } }),
    );
    assert!(full.limit_reached);
}

/// A field that is missing, renamed, or not a number is skipped; nothing is invented and
/// no percentage is hard-coded.
#[test]
fn missing_and_renamed_fields_leave_that_part_empty() {
    for value in [
        json!({}),
        json!({ "planUsage": {} }),
        json!({ "plan_usage": { "totalPercentUsed": 10 } }),
        json!({ "planUsage": "10" }),
        json!({ "planUsage": { "total_percent_used": 10 } }),
        json!({ "planUsage": { "totalPercentUsed": "soon", "autoPercentUsed": "  " } }),
        json!({ "planUsage": { "totalPercentUsed": -1 } }),
    ] {
        let mut status = blank_account_status();
        apply_period_usage(&mut status, &value);
        assert!(status.rate_limits.is_empty(), "{value}");
        assert!(status.limits.is_empty(), "{value}");
        assert!(!status.limit_reached, "{value}");
    }

    // One field present is enough for its own part only.
    let mut status = blank_account_status();
    apply_period_usage(
        &mut status,
        &json!({ "planUsage": { "apiPercentUsed": "12" } }),
    );
    assert!(status.rate_limits.is_empty());
    let ids: Vec<&str> = status.limits.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["api"]);
    assert_eq!(status.limits[0].windows[0].used_percent, 12.0);
}

#[test]
fn a_bad_cycle_only_costs_the_window_length() {
    for cycle in [
        json!({ "billingCycleStart": "yesterday", "billingCycleEnd": "1733011200000" }),
        json!({ "billingCycleStart": "1733011200000", "billingCycleEnd": "1730419200000" }),
        json!({ "billingCycleStart": "1730419200000" }),
    ] {
        let mut value = cycle;
        value["planUsage"] = json!({ "totalPercentUsed": 5 });
        let mut status = blank_account_status();
        apply_period_usage(&mut status, &value);
        assert_eq!(status.rate_limits[0].used_percent, 5.0);
        assert!(status.rate_limits[0].window_seconds.is_none(), "{value}");
    }
}

#[test]
fn a_full_pool_marks_only_its_group_and_all_full_marks_the_account() {
    let mut status = blank_account_status();
    apply_period_usage(
        &mut status,
        &json!({ "planUsage": { "totalPercentUsed": 99, "autoPercentUsed": "100" } }),
    );
    assert!(!status.limit_reached);
    assert!(!status.limits[0].reached);
    assert!(status.limits[1].reached);

    // Over the cap the bar is full, and the limit still counts as reached.
    let mut over = blank_account_status();
    apply_period_usage(
        &mut over,
        &json!({ "planUsage": { "autoPercentUsed": 140 } }),
    );
    assert_eq!(over.limits[0].windows[0].used_percent, 100.0);
    assert!(over.limits[0].reached && over.limit_reached);
}

/// A failed read is a note, never a lost login: the account page keeps showing who is
/// signed in with no quota rather than failing.
#[test]
fn a_failed_quota_read_keeps_the_login_and_the_windows_empty() {
    let mut status = blank_account_status();
    read_status_json(
        &mut status,
        &json!({ "isAuthenticated": true, "userInfo": { "email": "zhang@gmail.com" } }),
    );
    let before = status.clone();
    apply_usage_result(
        &mut status,
        Err("the Cursor login has expired; log in again".into()),
    );
    assert!(status.logged_in);
    assert_eq!(status.auth_mode.as_deref(), Some("cursor"));
    assert_eq!(status.email.as_deref(), Some("z***@gmail.com"));
    assert_eq!(status.source, Some(DataSource::Live));
    assert_eq!(status.as_of, before.as_of);
    assert!(status.rate_limits.is_empty() && status.limits.is_empty());
    assert!(!status.limit_reached);
    let note = status.note.unwrap();
    assert!(note.contains("cannot read the quota"), "{note}");
    assert!(note.contains("expired"), "{note}");
}

/// The login file sits where the CLI keeps it for the machine's own login.
#[test]
fn the_login_file_is_where_the_cli_keeps_it_on_every_platform() {
    let machine = |os: &str, key: &str| match (os, key) {
        ("windows", "APPDATA") => Some("/home/user/AppData/Roaming".to_owned()),
        (_, "HOME") => Some("/home/user".to_owned()),
        ("linux", "XDG_CONFIG_HOME") => Some("/home/user/.config".to_owned()),
        _ => None,
    };
    // The machine's own login, with no overrides.
    let at = |os: &str, key: &str| machine(os, key);
    assert_eq!(
        auth_file_in("windows", |key| at("windows", key)).unwrap(),
        Path::new("/home/user/AppData/Roaming/Cursor/auth.json")
    );
    assert_eq!(
        auth_file_in("macos", |key| at("macos", key)).unwrap(),
        Path::new("/home/user/.cursor/auth.json")
    );
    assert_eq!(
        auth_file_in("linux", |key| at("linux", key)).unwrap(),
        Path::new("/home/user/.config/cursor/auth.json")
    );
}

#[test]
fn only_a_non_empty_access_token_is_read() {
    assert_eq!(access_token(&json!({ "accessToken": "x" })), Some("x"));
    for login in [
        json!({}),
        json!({ "accessToken": "" }),
        json!({ "accessToken": "  " }),
        json!({ "refreshToken": "x" }),
    ] {
        assert_eq!(access_token(&login), None, "{login}");
    }
}

#[tokio::test]
async fn a_missing_login_file_is_an_error_and_not_a_request() {
    let home = tempfile::tempdir().unwrap();
    let provider = CursorAccounts::new(None);
    let err = provider
        .current_period_usage(&account(home.path()), None)
        .await
        .unwrap_err();
    assert!(err.contains("log in"), "{err}");
}

#[test]
fn spend_limit_usage_populates_team_windows_and_display_message_fallback() {
    let mut status = blank_account_status();
    let value = json!({
        "billingCycleStart": "1730419200000",
        "billingCycleEnd": "1733011200000",
        "spendLimitUsage": {
            "pooledLimit": "10000",
            "pooledUsed": 2500,
            "individualLimit": 4000,
            "individualUsed": 1000,
            "overallLimit": 14000,
            "overallUsed": 3500
        }
    });
    apply_period_usage(&mut status, &value);
    assert_eq!(status.rate_limits.len(), 1);
    assert!((status.rate_limits[0].used_percent - 25.0).abs() < 0.01);
    let ids: Vec<&str> = status.limits.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["all", "individual", "pooled"]);
    assert!(!status.limit_reached);

    let mut msg_only = blank_account_status();
    apply_period_usage(
        &mut msg_only,
        &json!({ "displayMessage": "Team plan managed by admin" }),
    );
    assert!(msg_only.rate_limits.is_empty());
    assert_eq!(msg_only.note.as_deref(), Some("Team plan managed by admin"));
}

#[tokio::test]
async fn transient_login_unknown_errors_are_not_cached() {
    let dir = tempfile::tempdir().unwrap();
    let count_file = dir.path().join("calls.txt");
    let cmd = if cfg!(windows) {
        let script = dir.path().join("cursor.ps1");
        std::fs::write(
            &script,
            format!(
                "$count = (Get-Content -Path '{}' -ErrorAction SilentlyContinue | Measure-Object -Line).Lines\n\
                 Add-Content -Path '{}' -Value '1'\n\
                 if ($count -eq 0) {{ Write-Error 'transient failure'; exit 1 }}\n\
                 Write-Output '{{\"isAuthenticated\":false}}'\n",
                count_file.display(),
                count_file.display()
            ),
        )
        .unwrap();
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            script.display().to_string(),
        ]
    } else {
        let script = dir.path().join("cursor.sh");
        std::fs::write(
            &script,
            format!(
                "count=$(wc -l < '{}' 2>/dev/null || echo 0)\n\
                 printf '1\\n' >> '{}'\n\
                 if [ \"$count\" -eq 0 ]; then echo 'transient failure' >&2; exit 1; fi\n\
                 printf '{{\"isAuthenticated\":false}}\\n'\n",
                count_file.display(),
                count_file.display()
            ),
        )
        .unwrap();
        vec!["sh".into(), script.display().to_string()]
    };

    let provider = CursorAccounts::new(Some(cmd));
    let acct = account(dir.path());

    // First call hits transient CLI failure -> login_unknown = true, must NOT be cached.
    let first = provider.status(&acct).await;
    assert!(first.login_unknown);

    // Second call must retry the CLI immediately without needing forget_status.
    let second = provider.status(&acct).await;
    assert!(!second.login_unknown);
    assert!(!second.logged_in);
    assert_eq!(second.note.as_deref(), Some("not logged in"));
}

#[tokio::test]
async fn cli_command_strips_inherited_account_env() {
    let home = tempfile::tempdir().unwrap();
    let provider = CursorAccounts::new(Some(vec!["cursor-agent".into()]));
    let mut acct = account(home.path());
    acct.proxy = Some("direct".into());
    let cmd = provider
        .build_command(&acct, &["status", "--format", "json"])
        .await
        .unwrap();
    let envs: std::collections::BTreeMap<String, Option<String>> = cmd
        .as_std()
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(envs.get("CURSOR_API_KEY"), Some(&None));
    assert_eq!(envs.get("CURSOR_AUTH_TOKEN"), Some(&None));
    for key in crossagents_core::inherited_account_env_keys() {
        assert_eq!(envs.get(&key), Some(&None), "{key} must not be inherited");
    }

    let login = provider.login_command(&acct);
    assert!(!login.env.contains_key("CURSOR_API_KEY"));
    assert!(!login.env.contains_key("CURSOR_AUTH_TOKEN"));
    assert!(login.env_remove.iter().any(|k| k == "CURSOR_API_KEY"));
    assert!(login.env_remove.iter().any(|k| k == "CURSOR_AUTH_TOKEN"));
}
