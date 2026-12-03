use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_core::{
    Account, AccountProvider, AccountStatus, Agent, AgentId, AgentStatus, CoreError, DataSource,
    EventKind, LoginCommand, ModelInfo, SessionUsage,
};

use super::{
    BrowserLogin, FlipLogin, GatedModels, PrintLogin, accounts_with, accounts_with_any, refused,
    status, wait_for, wait_for_login, worker_named, worker_on,
};
use crate::accounts::login::{find_url, page_address};
use crate::accounts::status::record_status;
use crate::accounts::{Accounts, Health, STATUS_TTL, Statuses};

#[test]
fn a_read_without_the_quota_keeps_the_last_one() {
    let statuses = Statuses::default();
    let (first, changed, _) =
        record_status(&statuses, "claude", status(true, Some(52.0), None));
    assert!(changed && first.rate_limits.len() == 1);

    // The usage call failed this time: the 52% stays, marked as the earlier read's.
    let (kept, changed, _) = record_status(
        &statuses,
        "claude",
        status(true, None, Some("no plan limits")),
    );
    assert_eq!(kept.rate_limits[0].used_percent, 52.0);
    assert_eq!(kept.source, Some(DataSource::Snapshot));
    assert_eq!(kept.as_of, first.as_of);
    assert!(kept.note.unwrap().contains("last read"));
    assert!(changed);

    // A new good read replaces it; the same figures again change nothing.
    let (newer, _, _) = record_status(&statuses, "claude", status(true, Some(60.0), None));
    assert_eq!(newer.rate_limits[0].used_percent, 60.0);
    let (_, changed, _) = record_status(&statuses, "claude", status(true, Some(60.0), None));
    assert!(!changed);

    // Logged out is believed, and the fall from `true` is a risk signal.
    let (out, _, signal) = record_status(&statuses, "claude", status(false, None, None));
    assert!(!out.logged_in && out.rate_limits.is_empty());
    assert_eq!(signal, Some(crossagents_orchestrator::risk::Signal::Logout));
}

/// A read that timed out or could not run the CLI is not a logout: it neither counts as
/// a risk signal nor shows the account logged out. A read that could tell still does.
#[test]
fn a_read_that_cannot_tell_is_not_a_logout() {
    let statuses = Statuses::default();
    record_status(&statuses, "claude", status(true, Some(40.0), None));
    let mut unknown = status(false, None, Some("`agent status` did not answer in 20 s"));
    unknown.login_unknown = true;
    let (shown, _, signal) = record_status(&statuses, "claude", unknown.clone());
    assert_eq!(signal, None);
    assert!(shown.logged_in && !shown.login_unknown, "{shown:?}");
    assert_eq!(shown.rate_limits[0].used_percent, 40.0);
    assert_eq!(shown.source, Some(DataSource::Snapshot));
    assert!(shown.note.unwrap().contains("did not answer"));
    // Again: still no signal, however many times the CLI fails.
    let (_, _, signal) = record_status(&statuses, "claude", unknown);
    assert_eq!(signal, None);
    // The CLI saying it is logged out is a signal, as before.
    let (out, _, signal) = record_status(&statuses, "claude", status(false, None, None));
    assert!(!out.logged_in);
    assert_eq!(signal, Some(crossagents_orchestrator::risk::Signal::Logout));
    // A first read that cannot tell is shown as it is.
    let fresh = Statuses::default();
    let mut first = status(false, None, Some("cannot run claude"));
    first.login_unknown = true;
    let (shown, _, signal) = record_status(&fresh, "claude", first);
    assert!(!shown.logged_in && shown.login_unknown && signal.is_none());
}

#[test]
fn finds_urls_in_tool_output() {
    assert_eq!(
        find_url("Open this link: https://auth.openai.com/oauth/authorize?x=1&y=2 to log in")
            .as_deref(),
        Some("https://auth.openai.com/oauth/authorize?x=1&y=2")
    );
    assert!(find_url("Starting local login server on http://localhost:1455.").is_none());
    assert_eq!(
        find_url("go to https://x.test/a.").as_deref(),
        Some("https://x.test/a")
    );
    assert!(find_url("no link here").is_none());
}

/// A login tool found as a `.cmd` runs under `cmd.exe`; stopping it must end what
/// that started too.
#[cfg(windows)]
#[tokio::test]
async fn stopping_a_login_ends_what_its_wrapper_started() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("fake-login.cmd");
    std::fs::write(&tool, "@ping -n 60 127.0.0.1 >NUL\n").unwrap();
    let mut command = tokio::process::Command::new(&tool);
    command
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true);
    let (child, tree) = crossagents_core::process::spawn_tree(&mut command).unwrap();
    let mut login = crate::accounts::login::LoginProcess { child, tree };
    let deadline = Instant::now() + Duration::from_secs(10);
    while login.tree.active_processes().unwrap() < 2 {
        assert!(Instant::now() < deadline, "ping never started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    login.kill();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !login.tree.is_empty().unwrap() {
        assert!(
            Instant::now() < deadline,
            "something of the login is still running"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[test]
fn a_served_login_page_is_reached_at_its_host_and_port() {
    assert_eq!(
        page_address("http://localhost:8322/").as_deref(),
        Some("localhost:8322")
    );
    assert_eq!(
        page_address("http://127.0.0.1:9000/login?x=1").as_deref(),
        Some("127.0.0.1:9000")
    );
    assert!(page_address("https://x.test/").is_none());
    assert!(page_address("http://localhost/").is_none());
}

#[tokio::test]
async fn model_refresh_clears_only_the_models_returned_for_the_account() {
    let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "models-test",
    })
    .await;
    let store = bus.store();
    store
        .record_unavailable_model("test-provider", &account.id, "restored", "invalid model")
        .await
        .unwrap();
    store
        .record_unavailable_model("test-provider", &account.id, "still-missing", "invalid model")
        .await
        .unwrap();
    store
        .record_unavailable_model("test-provider", "other", "restored", "invalid model")
        .await
        .unwrap();
    accounts.models(&account.id).await.unwrap();
    assert!(
        store
            .unavailable_model("test-provider", &account.id, "restored")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .unavailable_model("test-provider", &account.id, "still-missing")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .unavailable_model("test-provider", "other", "restored")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn offered_models_is_nonblocking_coalesced_and_account_scoped() {
    let provider = Arc::new(GatedModels {
        name: "test-provider",
        home: None,
        status_gate: None,
        reads: std::sync::atomic::AtomicUsize::new(0),
        gate: tokio::sync::Semaphore::new(0),
    });
    let (accounts, bus, _dir, mut account) = accounts_with_any(provider.clone()).await;
    let started = Instant::now();
    for _ in 0..10 {
        assert!(
            tokio::time::timeout(Duration::from_secs(1), accounts.offered_models("test-provider"))
                .await
                .unwrap()
                .is_empty()
        );
    }
    eprintln!("cold nonblocking model reads: {:?}", started.elapsed());
    wait_for(|| provider.reads.load(Ordering::SeqCst) == 1).await;
    // Editing the account must not accept the old in-flight result.
    account.label = "new-account-model".into();
    bus.store().update_account(&account).await.unwrap();
    assert!(accounts.offered_models("test-provider").await.is_empty());
    wait_for(|| provider.reads.load(Ordering::SeqCst) == 2).await;
    provider.gate.add_permits(2);
    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get(&account.id)
            .is_some_and(|r| !r.loading)
    })
    .await;
    assert_eq!(
        accounts.offered_models("test-provider").await,
        ["new-account-model"]
    );
    assert_eq!(
        accounts.offered_model_efforts("test-provider").await,
        BTreeMap::from([(
            "new-account-model".to_owned(),
            vec!["low".to_owned(), "high".to_owned()]
        )])
    );
    let speeds = accounts.offered_model_speeds("test-provider").await;
    assert_eq!(speeds["new-account-model"][0].id, "priority");
    assert_eq!(speeds["new-account-model"][0].name, "Fast");
    assert_eq!(provider.reads.load(Ordering::SeqCst), 2);
    // Plugin install/uninstall/refresh and successful login mark the account list stale (SWR):
    // prior models remain visible while the background re-probe runs.
    for kind in [
        EventKind::PluginChanged {
            name: "test-provider".into(),
        },
        EventKind::AccountLoginFinished {
            id: account.id.clone(),
            ok: true,
            message: None,
        },
    ] {
        let event = bus.publish(kind).await.unwrap();
        accounts.on_event(&event).await;
        assert_eq!(
            accounts.offered_models("test-provider").await,
            ["new-account-model"]
        );
        provider.gate.add_permits(1);
        wait_for(|| {
            accounts
                .model_reads
                .lock()
                .unwrap()
                .entries
                .get(&account.id)
                .is_some_and(|r| !r.loading)
        })
        .await;
        assert_eq!(
            accounts.offered_models("test-provider").await,
            ["new-account-model"]
        );
    }
    accounts.remove(&account.id).await.unwrap();
    assert!(accounts.offered_models("test-provider").await.is_empty());
    // A different hub owns a different cache, even with the same account id.
    let (other, _, _other_dir, _) = accounts_with_any(provider.clone()).await;
    assert!(other.offered_models("test-provider").await.is_empty());
}

#[tokio::test]
async fn visibility_toggle_does_not_clear_cached_models_and_refresh_uses_swr() {
    use std::sync::atomic::AtomicUsize;

    struct SwrProvider {
        model_reads: AtomicUsize,
        forget_calls: AtomicUsize,
        gate: tokio::sync::Semaphore,
        phase: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl AccountProvider for SwrProvider {
        fn name(&self) -> &str {
            "antigravity"
        }
        fn multi_account(&self) -> bool {
            false
        }
        fn default_home(&self) -> Option<PathBuf> {
            None
        }
        async fn status(&self, account: &Account) -> AccountStatus {
            PrintLogin {
                logged_in: true,
                url: "",
            }
            .status(account)
            .await
        }
        async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, _: &Account) -> Vec<ModelInfo> {
            self.model_reads.fetch_add(1, Ordering::SeqCst);
            self.gate.acquire().await.unwrap().forget();
            let list = if self.phase.load(Ordering::SeqCst) == 0 {
                vec!["gemini-3.8-flash", "gemini-3.1-pro"]
            } else {
                vec!["gemini-3.8-flash", "gemini-3.1-pro", "claude-sonnet-4"]
            };
            list.into_iter()
                .map(|id| ModelInfo {
                    id: id.into(),
                    name: id.into(),
                    description: None,
                    context_window: None,
                    credit_multiplier: None,
                    speeds: Vec::new(),
                    efforts: None,
                })
                .collect()
        }
        fn login_command(&self, _: &Account) -> LoginCommand {
            panic!("no login")
        }
        fn forget_status(&self, _: &Account) {
            self.forget_calls.fetch_add(1, Ordering::SeqCst);
        }
        fn agent_env(&self, _: &Account) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    let provider = Arc::new(SwrProvider {
        model_reads: AtomicUsize::new(0),
        forget_calls: AtomicUsize::new(0),
        gate: tokio::sync::Semaphore::new(1),
        phase: AtomicUsize::new(0),
    });
    let (accounts, _bus, _dir, account) = accounts_with_any(provider.clone()).await;
    accounts.watch();

    // Cold read returns [] and triggers 1 background probe, which completes to 2 models.
    assert!(accounts.offered_models("antigravity").await.is_empty());
    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get(&account.id)
            .is_some_and(|r| !r.loading)
    })
    .await;
    assert_eq!(
        accounts.offered_models("antigravity").await,
        ["gemini-3.8-flash", "gemini-3.1-pro"]
    );
    assert_eq!(provider.model_reads.load(Ordering::SeqCst), 1);
    assert_eq!(provider.forget_calls.load(Ordering::SeqCst), 0);

    // Toggling visibility (set_plugin_models) emits PluginChanged for SSE clients,
    // without wiping `model_reads`, without `forget_status`, and without re-probing.
    accounts
        .publish_plugin_visibility_changed("antigravity")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(
        accounts.offered_models("antigravity").await,
        ["gemini-3.8-flash", "gemini-3.1-pro"]
    );
    assert_eq!(provider.model_reads.load(Ordering::SeqCst), 1);
    assert_eq!(provider.forget_calls.load(Ordering::SeqCst), 0);

    // Explicit refresh marks entry stale (SWR): prior models stay visible immediately while
    // the new background probe is blocked on the semaphore, then swap cleanly once ready.
    provider.phase.store(1, Ordering::SeqCst);
    accounts.invalidate_model_reads(&account.id);
    assert_eq!(
        accounts.offered_models("antigravity").await,
        ["gemini-3.8-flash", "gemini-3.1-pro"]
    );
    wait_for(|| provider.model_reads.load(Ordering::SeqCst) == 2).await;
    assert_eq!(
        accounts.offered_models("antigravity").await,
        ["gemini-3.8-flash", "gemini-3.1-pro"]
    );
    provider.gate.add_permits(1);
    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get(&account.id)
            .is_some_and(|r| !r.loading)
    })
    .await;
    assert_eq!(
        accounts.offered_models("antigravity").await,
        ["gemini-3.8-flash", "gemini-3.1-pro", "claude-sonnet-4"]
    );
}

#[tokio::test]
async fn a_slow_model_provider_does_not_hold_back_another_provider() {
    let slow = Arc::new(GatedModels {
        name: "slow",
        home: None,
        status_gate: None,
        reads: std::sync::atomic::AtomicUsize::new(0),
        gate: tokio::sync::Semaphore::new(0),
    });
    let (_, bus, dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "models-test",
    })
    .await;
    let mut slow_account = account.clone();
    slow_account.id = "slow-work".into();
    slow_account.provider = "slow".into();
    bus.store().insert_account(&slow_account).await.unwrap();
    let accounts = Accounts::new(
        bus,
        vec![
            slow.clone(),
            Arc::new(PrintLogin {
                logged_in: true,
                url: "models-test",
            }),
        ],
        dir.path().to_path_buf(),
    );
    assert!(accounts.offered_models("slow").await.is_empty());
    assert!(accounts.offered_models("test-provider").await.is_empty());
    wait_for(|| {
        accounts
            .model_reads
            .lock()
            .unwrap()
            .entries
            .get(&account.id)
            .is_some_and(|r| !r.loading)
    })
    .await;
    assert_eq!(accounts.offered_models("test-provider").await, ["restored"]);
    assert!(accounts.offered_models("slow").await.is_empty());
    slow.gate.add_permits(1);
}

#[tokio::test]
async fn a_risk_hit_pauses_the_account_and_stops_its_agents() {
    let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "",
    })
    .await;
    let store = bus.store();
    let agent = Agent {
        id: AgentId::new(),
        name: "worker".into(),
        name_source: Default::default(),
        plugin: "test-provider".into(),
        driver: None,
        model: None,
        home: _dir.path().join("worker"),
        cwd: _dir.path().join("worker"),
        config: serde_json::json!({ "account": account.id }),
        status: AgentStatus::Idle,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: None,
    };
    store.insert_agent(&agent).await.unwrap();
    assert!(accounts.fit(&account.id, None).await.at_risk.is_none());

    // Two risk signals trip the account-level breaker.
    accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
        .await;
    let tripped = accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Logout)
        .await;
    assert!(tripped.is_some(), "the account-level breaker trips");

    assert!(accounts.is_at_risk(&account.id));
    assert!(accounts.risk_reason(&account.id).is_some());
    // Every way of weighing it says at-risk, so routing cannot pick it.
    let fit = accounts.fit(&account.id, None).await;
    assert!(fit.at_risk.is_some());
    assert!(matches!(fit.health, Health::Exhausted(_)), "{fit:?}");
    assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());

    // Every agent bound to it is stopped.
    let stopped = store
        .get_agent(agent.id)
        .await
        .unwrap();
    assert_eq!(stopped.status, AgentStatus::Stopped);

    // No retry: a later signal records nothing and the first reason stands.
    let reason = accounts.risk_reason(&account.id);
    assert!(
        accounts
            .record_risk(
                &account.id,
                crossagents_orchestrator::risk::Signal::IdentityCheck,
            )
            .await
            .is_none()
    );
    assert_eq!(accounts.risk_reason(&account.id), reason);

    // Only a person re-arms it (`POST /v1/accounts/{id}/rearm`), and only once.
    assert!(accounts.clear_risk(&account.id).await);
    assert!(accounts.fit(&account.id, None).await.at_risk.is_none());
    assert!(!accounts.clear_risk(&account.id).await);
}

/// The real observe entry: an agent's rate-limit report carrying the vendor's refusal.
/// A quota refusal is not a risk signal; a human check is, and two of them pause.
#[tokio::test]
async fn a_human_check_in_a_rate_limit_report_pauses_through_observe() {
    let (accounts, bus, dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "",
    })
    .await;
    let agent = worker_on(&bus, &dir, &account, AgentStatus::Running).await;

    // "rate limit" / "overloaded" name no human check: nothing pauses, however often.
    for _ in 0..3 {
        accounts
            .observe(agent.id, &refused("rate limit exceeded, try again later"))
            .await;
    }
    assert!(!accounts.is_at_risk(&account.id));

    // One vendor refusal naming a human check is below the two-signal floor.
    accounts
        .observe(agent.id, &refused("Identity verification is required"))
        .await;
    assert!(!accounts.is_at_risk(&account.id));
    // The second pauses the account and stops the agent that reported it.
    accounts
        .observe(agent.id, &refused("Please complete the captcha"))
        .await;
    assert!(accounts.is_at_risk(&account.id));
    assert!(
        accounts
            .risk_reason(&account.id)
            .unwrap()
            .contains("captcha")
    );
    assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
    assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
    assert_eq!(
        bus.store()
            .get_agent(agent.id)
            .await
            .unwrap()
            .status,
        AgentStatus::Stopped
    );
}

/// The real status-refresh path: a login that falls from true to false. It takes two
/// falls in the window to pause, and each fall is classified where the read is stored.
#[tokio::test]
async fn a_login_that_falls_away_pauses_through_a_status_refresh() {
    let provider = Arc::new(FlipLogin::new(true));
    let (accounts, _bus, _dir, account) = accounts_with_any(provider.clone()).await;
    // First read caches "logged in"; there is no previous, so no signal.
    assert!(accounts.status(&account.id).await.unwrap().logged_in);

    // Falls once: one signal, below the floor.
    provider.set(false);
    accounts.refresh_status(account.clone(), provider.clone());
    wait_for(|| !accounts.statuses.lock().unwrap()[&account.id].1.logged_in).await;
    assert!(!accounts.is_at_risk(&account.id));

    // Back up, then falls again: the second signal pauses and excludes it.
    provider.set(true);
    accounts.refresh_status(account.clone(), provider.clone());
    wait_for(|| accounts.statuses.lock().unwrap()[&account.id].1.logged_in).await;
    provider.set(false);
    accounts.refresh_status(account.clone(), provider.clone());
    wait_for(|| accounts.is_at_risk(&account.id)).await;

    assert!(
        accounts
            .risk_reason(&account.id)
            .unwrap()
            .contains("login dropped")
    );
    assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
    assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
}

/// After a hit nothing probes or retries the account: fit, weigh, status and further
/// signals leave the provider untouched, and the pause stays until a person clears it.
#[tokio::test]
async fn an_at_risk_account_is_never_probed_or_retried() {
    let provider = Arc::new(FlipLogin::new(true));
    let (accounts, _bus, _dir, account) = accounts_with_any(provider.clone()).await;
    accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
        .await;
    accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Logout)
        .await;
    assert!(accounts.is_at_risk(&account.id));
    let reads = provider.reads.load(Ordering::SeqCst);

    assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
    assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
    let status = accounts.status(&account.id).await.unwrap();
    assert!(!status.logged_in && status.note.is_some());
    // Another signal is ignored, not another try.
    assert!(
        accounts
            .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
            .await
            .is_none()
    );
    assert_eq!(
        provider.reads.load(Ordering::SeqCst),
        reads,
        "a paused account must never be probed again"
    );

    // Only a person re-arms it.
    accounts.clear_risk(&account.id).await;
    assert!(!accounts.is_at_risk(&account.id));
}

#[tokio::test]
async fn health_refreshes_a_refusal_without_a_running_agent() {
    let (accounts, _bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "",
    })
    .await;
    accounts.status(&account.id).await.unwrap();
    accounts.mark_reached(&account.id, "refused");
    {
        let mut statuses = accounts.statuses.lock().unwrap();
        statuses.get_mut(&account.id).unwrap().0 = Instant::now() - STATUS_TTL;
    }
    assert!(matches!(
        accounts.health(&account.id, None).await,
        Health::Exhausted(_)
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if accounts.health(&account.id, None).await == Health::Ok {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("background status read should clear the old refusal");
}

#[tokio::test]
async fn health_uses_a_resolved_default_model() {
    let (accounts, _bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "",
    })
    .await;
    accounts.status(&account.id).await.unwrap();
    accounts
        .default_models
        .lock()
        .unwrap()
        .insert(account.id.clone(), "claude-sonnet-4".into());
    accounts
        .statuses
        .lock()
        .unwrap()
        .get_mut(&account.id)
        .unwrap()
        .1
        .limits = vec![crossagents_core::LimitGroup {
        id: "sonnet".into(),
        name: Some("Sonnet".into()),
        model: Some("sonnet".into()),
        windows: Vec::new(),
        reached: true,
    }];
    assert!(
        matches!(accounts.health(&account.id, None).await, Health::Exhausted(reason) if reason.contains("sonnet"))
    );
    assert_eq!(
        accounts.health(&account.id, Some("claude-opus-4")).await,
        Health::Ok
    );
}

/// `agent login` prints its page on stdout and keeps running; the hub hands the link to
/// the GUI at once and says how the login ended when the tool stops.
#[tokio::test]
async fn a_login_prints_its_page_and_finishes() {
    let url = "https://auth.example.com/login?challenge=abc";
    let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url,
    })
    .await;
    let mut events = bus.subscribe();
    let started = accounts.login(&account.id).await.unwrap();
    assert_eq!(started.url.as_deref(), Some(url));
    assert!(started.manual.is_none());
    assert!(started.command.contains("cmd.exe") || started.command.contains("sh"));
    assert_eq!(
        wait_for_login(&mut events).await,
        (Some(url.to_owned()), Some(true))
    );
}

/// A tool that opens the browser itself: there is no page for
/// the hub to show, and the account turning logged in is what ends the wait.
#[tokio::test]
async fn a_login_that_opens_the_browser_is_watched_without_a_page() {
    let logged_in = Arc::new(AtomicBool::new(false));
    let provider = BrowserLogin(logged_in.clone());
    let (accounts, bus, _dir, account) = accounts_with_any(Arc::new(provider)).await;
    let mut events = bus.subscribe();
    let started = accounts.login(&account.id).await.unwrap();
    assert!(started.url.is_none(), "nothing to open: the tool did it");
    assert!(started.manual.is_none());
    logged_in.store(true, Ordering::SeqCst);

    let mut saw_pending = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("the login should finish")
            .expect("the bus should stay up");
        match event.kind {
            EventKind::AccountLoginPending { url, .. } => {
                assert!(url.is_none());
                saw_pending = true;
            }
            EventKind::AccountLoginFinished { ok, message, .. } => {
                assert!(ok, "{message:?}");
                break;
            }
            _ => {}
        }
    }
    assert!(saw_pending, "the person is told the browser is waiting");
}

/// The same tool that ends logged out ends the login as a failure, with what it said.
#[tokio::test]
async fn a_login_that_ends_logged_out_fails() {
    let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
        logged_in: false,
        url: "https://auth.example.com/login?challenge=def",
    })
    .await;
    let mut events = bus.subscribe();
    accounts.login(&account.id).await.unwrap();
    assert_eq!(
        wait_for_login(&mut events).await,
        (
            Some("https://auth.example.com/login?challenge=def".to_owned()),
            Some(false)
        )
    );
}

#[tokio::test]
async fn a_login_clears_cached_logged_out_status_before_checking() {
    struct CachedLogin {
        logged_in: Arc<AtomicBool>,
        cached_logged_in: std::sync::Mutex<Option<bool>>,
        url: &'static str,
    }

    #[async_trait::async_trait]
    impl AccountProvider for CachedLogin {
        fn name(&self) -> &str {
            "cached-cli"
        }
        fn default_home(&self) -> Option<PathBuf> {
            None
        }
        async fn status(&self, _account: &Account) -> AccountStatus {
            let mut cache = self.cached_logged_in.lock().unwrap();
            let value = *cache.get_or_insert_with(|| self.logged_in.load(Ordering::SeqCst));
            AccountStatus {
                logged_in: value,
                auth_mode: None,
                email: None,
                plan: None,
                subscription_until: None,
                rate_limits: Vec::new(),
                limit_reached: false,
                credits: None,
                limits: Vec::new(),
                reset_credits: Vec::new(),
                source: Some(DataSource::Live),
                as_of: Some(Utc::now()),
                note: None,
                login_unknown: false,
            }
        }
        async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
            Vec::new()
        }
        fn login_command(&self, _account: &Account) -> LoginCommand {
            let command = if cfg!(windows) {
                vec![
                    "cmd.exe".into(),
                    "/c".into(),
                    format!("echo Open this page: {}", self.url),
                ]
            } else {
                vec![
                    "sh".into(),
                    "-c".into(),
                    format!("printf '%s\\n' 'Open this page: {}'", self.url),
                ]
            };
            LoginCommand {
                command,
                env: BTreeMap::new(),
                env_remove: Vec::new(),
                serves: None,
                opens_browser: false,
            }
        }
        fn forget_status(&self, _account: &Account) {
            *self.cached_logged_in.lock().unwrap() = None;
        }
        fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    let logged_in = Arc::new(AtomicBool::new(false));
    let url = "https://login.example.com/device/selectAccounts?challenge=xyz";
    let (accounts, bus, _dir, account) = accounts_with_any(Arc::new(CachedLogin {
        logged_in: logged_in.clone(),
        cached_logged_in: std::sync::Mutex::new(None),
        url,
    }))
    .await;
    assert!(!accounts.status(&account.id).await.unwrap().logged_in);
    logged_in.store(true, Ordering::SeqCst);

    let mut events = bus.subscribe();
    accounts.login(&account.id).await.unwrap();
    assert_eq!(
        wait_for_login(&mut events).await,
        (Some(url.to_owned()), Some(true))
    );
}

#[tokio::test]
async fn pause_and_stop_invokes_agent_stopper_for_active_agents_on_paused_account() {
    struct RecordingStopper(std::sync::Mutex<Vec<crossagents_core::AgentId>>);
    #[async_trait::async_trait]
    impl crate::accounts::AgentStopper for RecordingStopper {
        async fn stop_agent(&self, id: crossagents_core::AgentId) -> Result<(), CoreError> {
            self.0.lock().unwrap().push(id);
            Ok(())
        }
    }

    let (accounts, bus, dir, account) = accounts_with(PrintLogin {
        logged_in: true,
        url: "",
    })
    .await;
    let stopper = Arc::new(RecordingStopper(std::sync::Mutex::new(Vec::new())));
    let trait_obj: Arc<dyn crate::accounts::AgentStopper> = stopper.clone();
    accounts.set_stopper(Arc::downgrade(&trait_obj));

    let running = worker_named(&bus, &dir, &account, "worker-running", AgentStatus::Running).await;
    let stopped = worker_named(&bus, &dir, &account, "worker-stopped", AgentStatus::Stopped).await;

    accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
        .await;
    let tripped = accounts
        .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Logout)
        .await;
    assert!(tripped.is_some());
    let calls = stopper.0.lock().unwrap().clone();
    assert_eq!(calls, vec![running.id]);
    assert!(!calls.contains(&stopped.id));
}
