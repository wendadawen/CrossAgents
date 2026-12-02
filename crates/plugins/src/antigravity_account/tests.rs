use super::*;
use chrono::Utc;
use crossagents_drivers::locate::Cli;

#[tokio::test]
async fn model_listing_does_not_run_quota_reports() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("slow-reports.mjs");
    let calls = dir.path().join("calls.txt");
    std::fs::write(
        &script,
        format!(
            r#"
import {{ appendFileSync }} from 'node:fs';
appendFileSync({:?}, process.argv.slice(2).join(' ') + '\n');
if (process.argv[2] === 'models') console.log('gemini-3.8-flash-high');
else {{ await new Promise(r => setTimeout(r, 800)); console.log('{{}}'); }}
"#,
            calls.display().to_string()
        ),
    )
    .unwrap();
    let provider = AntigravityAccounts::new(
        Some(vec!["node".into(), script.display().to_string()]),
        None,
    );
    let started = Instant::now();
    let models = provider.models(&account(dir.path())).await;
    eprintln!("model listing elapsed: {:?}", started.elapsed());
    assert_eq!(models[0].id, "gemini-3.8-flash-high");
    assert_eq!(std::fs::read_to_string(calls).unwrap(), "models\n");
}

fn account(home: &std::path::Path) -> Account {
    Account {
        api: None,
        egress: None,
        proxy: None,
        id: "antigravity-main".into(),
        provider: "antigravity".into(),
        label: "Antigravity".into(),
        home: home.to_path_buf(),
        created_at: Utc::now(),
    }
}

/// A stand-in for `agy models`.
fn fake_cli(answer: &str) -> (Vec<String>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake-agy.mjs");
    std::fs::write(&script, format!(r#"
const args = process.argv.slice(2);
if (args[0] === 'models') process.stdout.write({answer:?});
else if (args[1] === '/usage') process.stdout.write(JSON.stringify({{groups:[{{name:'Gemini',buckets:[{{name:'5 hours',remaining_fraction:0.75,reset_time:'2026-11-17T00:00:00Z'}}]}}]}}));
else if (args[1] === '/credits') process.stdout.write(JSON.stringify({{remaining_credits:0,plan_name:'Google AI Pro'}}));
else process.exit(1);
"#)).unwrap();
    (vec!["node".into(), script.display().to_string()], dir)
}

#[tokio::test]
async fn a_signed_out_cli_says_so_and_offers_the_login() {
    let (cli, _dir) = fake_cli("Error: Please sign in to view available models.");
    let home = tempfile::tempdir().unwrap();
    let accounts = AntigravityAccounts::new(Some(cli), None);
    let status = accounts.status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert!(status.auth_mode.is_none());
    assert_eq!(status.note.as_deref(), Some(SIGN_IN_NOTE));
    assert!(accounts.models(&account(home.path())).await.is_empty());
}

#[tokio::test]
async fn a_listing_is_a_signed_in_account_with_models() {
    let (cli, _dir) = fake_cli(
        "Gemini 3.8 Flash (High)   gemini-3.8-flash-high\n\
         Gemini 3.1 Pro (High)     gemini-3.1-pro-high\n\
         auto\n",
    );
    let home = tempfile::tempdir().unwrap();
    let accounts = AntigravityAccounts::new(Some(cli), None);
    let status = accounts.status(&account(home.path())).await;
    assert!(status.logged_in);
    assert_eq!(status.auth_mode.as_deref(), Some("google"));
    assert!(status.note.is_none());
    assert_eq!(status.plan.as_deref(), Some("Google AI Pro"));
    assert_eq!(status.rate_limits[0].used_percent, 25.0);
    assert_eq!(
        status.credits.as_ref().unwrap().balance.as_deref(),
        Some("0")
    );
    assert_eq!(status.source, Some(DataSource::Live));
    let models: Vec<_> = accounts
        .models(&account(home.path()))
        .await
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(
        models,
        ["gemini-3.8-flash-high", "gemini-3.1-pro-high", "auto"]
    );
}

#[tokio::test]
async fn a_cli_that_is_not_installed_is_not_a_signed_in_account() {
    let home = tempfile::tempdir().unwrap();
    let accounts = AntigravityAccounts::new(None, None);
    let status = accounts.status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert_eq!(status.note.as_deref(), Some(NOT_INSTALLED));
    // Never returns hardcoded/preset fallback models when the CLI cannot be asked.
    let models = accounts.models(&account(home.path())).await;
    assert!(models.is_empty(), "{models:?}");
}

#[tokio::test]
async fn the_login_runs_the_helper_against_the_cli_and_a_local_page() {
    let home = tempfile::tempdir().unwrap();
    let accounts = AntigravityAccounts::new(
        Some(vec!["agy".into()]),
        Some(vec!["crossagents".into(), "agy-login".into()]),
    );
    let login = accounts.login_command(&account(home.path()));
    assert_eq!(login.command[..2], ["crossagents", "agy-login"]);
    assert_eq!(login.command[2], "--port");
    let port: u16 = login.command[3].parse().expect("a port");
    assert_eq!(login.command[4..], ["--command", "agy"]);
    assert_eq!(
        login.serves.as_deref(),
        Some(format!("http://127.0.0.1:{port}/").as_str())
    );
    assert!(!login.opens_browser);
    // The login carries only the proxy policy's variables, whatever this shell has
    // set: the system proxy variables are passed through, nothing else is added.
    let (env, env_remove) = crate::login_env_with_proxy(Vec::new(), None);
    assert_eq!(login.env, env);
    assert_eq!(login.env_remove, env_remove);
    let is_proxy_var = |key: &str| {
        let key = key.to_ascii_uppercase();
        key.ends_with("_PROXY") || key == "NO_PROXY"
    };
    assert!(login.env.keys().all(|k| is_proxy_var(k)));
    assert!(login.env_remove.iter().all(|k| is_proxy_var(k)));
}

#[test]
fn the_default_home_is_the_machines() {
    let accounts = AntigravityAccounts::default();
    let home = accounts.default_home().expect("a home");
    assert!(home.is_absolute());
}

#[tokio::test]
async fn a_network_error_is_not_a_login() {
    let (cli, _dir) = fake_cli("Error: network unavailable");
    let accounts = AntigravityAccounts::new(Some(cli), None);
    let home = tempfile::tempdir().unwrap();
    let status = accounts.status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert_eq!(status.note.as_deref(), Some("Error: network unavailable"));
}

#[tokio::test]
async fn a_report_refusal_keeps_the_login_but_shows_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("refused.mjs");
    std::fs::write(&script, r#"
if (process.argv[2] === 'models') console.log('gemini-3.8-flash-high');
else { console.log(JSON.stringify({status:'ERROR',error:'Eligibility check failed: account unavailable'})); process.exitCode=1; }
"#).unwrap();
    let accounts = AntigravityAccounts::new(
        Some(vec!["node".into(), script.display().to_string()]),
        None,
    );
    let status = accounts.status(&account(dir.path())).await;
    assert!(status.logged_in);
    assert!(status.rate_limits.is_empty());
    assert!(status.credits.is_none());
    assert!(status.source.is_none() && status.as_of.is_none());
    let note = status.note.unwrap();
    assert!(
        note.starts_with("Antigravity /usage: Eligibility check failed: account unavailable")
    );
    assert!(
        note.contains("Antigravity /credits: Eligibility check failed: account unavailable")
    );
    assert!(note.contains("美国代理出口不保证账号地区资格"));
    assert!(note.contains("https://policies.google.com/terms"));
    assert!(note.contains("https://policies.google.com/country-association-form"));
    assert!(note.contains("未验证账号地区"));
}

#[test]
fn unrelated_errors_are_not_rewritten_as_eligibility_failures() {
    assert_eq!(
        eligibility_note("Error: network unavailable".into()),
        "Error: network unavailable"
    );
}

#[tokio::test]
async fn model_cache_is_coalesced_and_invalidated_by_account_or_login_changes() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("models.mjs");
    let calls = dir.path().join("calls.txt");
    std::fs::write(
        &script,
        format!(
            r#"
import {{ appendFileSync }} from 'node:fs';
appendFileSync({:?}, 'models\n');
console.log('gemini-3.8-flash-high');
"#,
            calls.display().to_string()
        ),
    )
    .unwrap();
    let provider = AntigravityAccounts::new(
        Some(vec!["node".into(), script.display().to_string()]),
        None,
    );
    let mut first = account(dir.path());
    tokio::join!(provider.models(&first), provider.models(&first));
    assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 1);
    first.proxy = Some("direct".into());
    provider.models(&first).await;
    assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 2);
    provider.forget_status(&first);
    provider.models(&first).await;
    assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 3);
}

#[tokio::test]
async fn quota_groups_preserve_unknowns_and_only_all_depleted_means_exhausted() {
    let accounts = AntigravityAccounts::new(None, None);
    let home = tempfile::tempdir().unwrap();
    let mut status = accounts.status(&account(home.path())).await;
    apply_quota(&mut status, &serde_json::json!({"groups":[
        {"name":"Gemini", "buckets":[
            {"name":"5 hours", "remaining_fraction":0.0, "reset_time":"2026-11-17T00:00:00Z"},
            {"name":"Weekly", "remaining_fraction":0.2},
            {"name":"Unknown"},
            {"name":"Disabled", "remaining_fraction":0.0,"disabled":true},
            {"name":"Invalid", "remaining_fraction":2.0}
        ]},
        {"name":"Claude and GPT", "buckets":[{"name":"Weekly","remaining_fraction":1.0}]}
    ]})).unwrap();
    assert_eq!(status.limits.len(), 2);
    assert_eq!(status.limits[0].windows.len(), 2);
    assert!(status.limits[0].reached);
    assert!(!status.limit_reached);
    assert!(status.rate_limits[0].resets_at.is_some());
    assert_eq!(status.rate_limits[0].window_seconds, None);
    assert!(apply_credits(&mut status, &serde_json::json!({})).is_err());
    assert!(status.credits.is_none());
}

#[tokio::test]
async fn a_cli_installed_after_start_is_picked_up_without_restart() {
    let dir = tempfile::tempdir().unwrap();
    let bin = if cfg!(windows) {
        dir.path().join("agy-late.cmd")
    } else {
        dir.path().join("agy-late")
    };
    let toml = format!(
        "[ paths ]\n{} = [{:?}]\n",
        crossagents_drivers::locate::os_name(),
        bin.display().to_string()
    );
    let locator: crossagents_drivers::locate::Locator = toml::from_str(&toml).unwrap();
    let cli = Cli::new(Vec::new(), locator, Default::default());
    let accounts = AntigravityAccounts {
        cli: CliLookup::Live(Some(cli)),
        login: Some(vec!["crossagents".into(), "agy-login".into()]),
        live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
        model_epoch: std::sync::atomic::AtomicU64::new(0),
        model_cache: tokio::sync::Mutex::default(),
        model_inflight: StdMutex::default(),
    };

    // Before the CLI is installed, status reports NOT_INSTALLED.
    let status = accounts.status(&account(dir.path())).await;
    assert_eq!(status.note.as_deref(), Some(NOT_INSTALLED));

    // Once installed while the hub is running, login_command and status find it at once.
    #[cfg(windows)]
    std::fs::write(
        &bin,
        "@echo off\r\necho Error: Please sign in to view available models.\r\nexit /b 1\r\n",
    )
    .unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(
            &bin,
            "#!/bin/sh\necho 'Error: Please sign in to view available models.'\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let login = accounts.login_command(&account(dir.path()));
    assert_eq!(
        login.command[4..],
        ["--command", &bin.display().to_string()]
    );
    let status = accounts.status(&account(dir.path())).await;
    assert_eq!(status.note.as_deref(), Some(SIGN_IN_NOTE));
}

#[test]
fn parses_real_printmode_command_data_envelope() {
    let mut status = AccountStatus {
        logged_in: true,
        auth_mode: Some("google".into()),
        ..crate::account_common::blank_account_status()
    };
    let usage = serde_json::json!({
        "conversation_id": "",
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.92,
                                "reset_time": "2026-12-01T14:31:34Z"
                            },
                            {
                                "id": "gemini-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.70,
                                "reset_time": "2026-11-24T19:31:34Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            {
                                "id": "3p-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 1.0,
                                "reset_time": "2026-12-01T17:47:09Z"
                            }
                        ]
                    }
                ]
            }
        }
    });
    let credits = serde_json::json!({
        "conversation_id": "",
        "status": "SUCCESS",
        "command": {
            "name": "credits",
            "data": {
                "remaining_credits": 0,
                "upgrade_uri": "https://antigravity.google/g1-upgrade"
            }
        }
    });

    apply_quota(&mut status, &usage).unwrap();
    apply_credits(&mut status, &credits).unwrap();
    assert_eq!(status.limits.len(), 2);
    assert_eq!(status.limits[0].name.as_deref(), Some("Gemini Models"));
    assert_eq!(status.limits[0].windows[0].window_seconds, Some(7 * 24 * 3600));
    assert_eq!(status.limits[0].windows[1].window_seconds, Some(5 * 3600));
    assert!((status.limits[0].windows[1].used_percent - 30.0).abs() < 1e-6);
    assert_eq!(status.rate_limits.len(), 2);
    assert_eq!(status.credits.as_ref().unwrap().balance.as_deref(), Some("0"));
    assert_eq!(status.source, Some(DataSource::Live));
}

/// A CLI log directory under a fake home, with `(file name, age, text)` logs.
fn write_logs(home: &std::path::Path, logs: &[(&str, u64, &str)]) {
    let dir = home.join(".gemini").join("antigravity-cli").join("log");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, age_secs, text) in logs {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        let at = SystemTime::now() - Duration::from_secs(*age_secs);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }
}

#[test]
fn the_login_email_is_the_last_sign_in_of_the_newest_log_that_has_one() {
    let home = tempfile::tempdir().unwrap();
    write_logs(
        home.path(),
        &[
            (
                "cli-old.log",
                3600,
                "OAuth: authenticated successfully as newer-old@example.com\n",
            ),
            (
                "cli-new.log",
                60,
                "noise\nOAuth: authenticated successfully as first@example.com\n\
                 applyAuthResult: email=\"second@example.com\", ok\nnot a line\n",
            ),
            ("cli-newest-quiet.log", 10, "just a refresh\n"),
        ],
    );
    assert_eq!(login_email(home.path()).as_deref(), Some("second@example.com"));
    assert_eq!(
        account_email(home.path(), true).as_deref(),
        Some("s***@example.com")
    );
}

#[test]
fn a_signed_out_account_or_a_missing_log_shows_no_email() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(login_email(home.path()), None);
    write_logs(
        home.path(),
        &[("cli-1.log", 5, "OAuth: authenticated successfully as ada@example.com\n")],
    );
    assert_eq!(account_email(home.path(), false), None);
    assert_eq!(
        account_email(home.path(), true).as_deref(),
        Some("a***@example.com")
    );
}

#[test]
fn only_the_tail_of_a_large_log_is_read() {
    let home = tempfile::tempdir().unwrap();
    let padding = "x".repeat(1024).repeat(1024 * 3);
    let early = "applyAuthResult: email=early@example.com\n";
    let only_early = format!("{early}{padding}");
    write_logs(home.path(), &[("cli-early.log", 5, only_early.as_str())]);
    assert_eq!(login_email(home.path()), None, "the sign-in is before the read window");
    let with_late = format!("{early}{padding}applyAuthResult: email=late@example.com\n");
    write_logs(home.path(), &[("cli-late.log", 5, with_late.as_str())]);
    assert_eq!(login_email(home.path()).as_deref(), Some("late@example.com"));
}

#[test]
fn a_line_without_a_real_address_is_not_an_email() {
    assert_eq!(login_email_of_line("OAuth: authenticated successfully as nobody"), None);
    assert_eq!(login_email_of_line("applyAuthResult: email=@x.com"), None);
    assert_eq!(
        login_email_of_line("OAuth: authenticated successfully as a@b.com."),
        Some("a@b.com".to_owned())
    );
}

#[tokio::test]
async fn a_signed_out_status_shows_no_log_email() {
    let home = tempfile::tempdir().unwrap();
    write_logs(
        home.path(),
        &[("cli-1.log", 5, "OAuth: authenticated successfully as ada@example.com\n")],
    );
    let provider = AntigravityAccounts::new(
        Some(vec!["node".into(), "/nonexistent/agy.mjs".into()]),
        None,
    );
    let status = provider.status(&account(home.path())).await;
    assert!(!status.logged_in);
    assert_eq!(status.email, None, "signed out: no email shown");
}

#[tokio::test]
async fn proxy_only_account_refuses_direct_without_spawning_cli() {
    let dir = tempfile::tempdir().unwrap();
    let calls = dir.path().join("calls.txt");
    let script = dir.path().join("agy.mjs");
    std::fs::write(
        &script,
        format!(
            "import {{ appendFileSync }} from 'node:fs'; appendFileSync({:?}, 'run\\n');",
            calls.display().to_string()
        ),
    )
    .unwrap();
    let provider = AntigravityAccounts::new(
        Some(vec!["node".into(), script.display().to_string()]),
        None,
    );
    let mut acct = account(dir.path());
    acct.egress = Some(EgressPolicy::ProxyOnly);
    acct.proxy = Some("direct".into());
    let status = provider.status(&acct).await;
    assert!(!status.logged_in);
    assert!(status.login_unknown);
    assert!(
        status.note.as_deref().is_some_and(|n| n.contains("proxy_only")),
        "{:?}",
        status.note
    );
    assert!(!calls.exists(), "must fail closed before spawning CLI");
}

#[tokio::test]
async fn an_unknown_login_is_not_cached() {
    let dir = tempfile::tempdir().unwrap();
    let provider = AntigravityAccounts::new(
        Some(vec!["/nonexistent/agy-for-test".into()]),
        None,
    );
    let acct = account(dir.path());
    let status = provider.status(&acct).await;
    assert!(status.login_unknown);
    assert!(
        !provider.live.contains(&acct),
        "a failed probe must be asked again, not served for a minute"
    );
}
