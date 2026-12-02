//! "Check now" on a plugin's row: one real end-to-end session on its CLI using the
//! preferred account credentials and active network/proxy rules.
//!
//! `POST /v1/plugins/{name}/self-check` answers at once; the session runs in the background
//! in an empty temporary directory, with every permission denied, and waits for a non-empty
//! assistant reply before recording `ok`. Auth errors, quota limits, CN-direct blocks, timeouts,
//! and protocol errors are classified accurately instead of falsely marking the CLI `known_good`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_api_types::AccountSelfCheck;
use crossagents_core::{
    Account, Agent, AgentId, AgentStatus, Driver, EventBus, EventKind, ExitCause, NameSource,
    PermissionPolicy, SessionEventKind, SessionSpec,
};
use tokio::sync::mpsc;

use crate::accounts::Accounts;
use crate::plugins::cli_runs::{CliRuns, SelfCheckRecord, protocol_failure};

/// How long the one turn may take before the check gives up and marks a failure/timeout.
const TURN_TIMEOUT: Duration = Duration::from_secs(60);

fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Default)]
struct RunningChecks {
    plugins: HashSet<String>,
    accounts: HashSet<String>,
}

struct CheckGuard {
    check: Arc<SelfCheck>,
    plugin: Option<String>,
    account_id: Option<String>,
}

impl Drop for CheckGuard {
    fn drop(&mut self) {
        self.check
            .release(self.plugin.as_deref(), self.account_id.as_deref());
    }
}

#[derive(Default)]
pub(crate) struct SelfCheck {
    running: std::sync::Mutex<RunningChecks>,
    account_results: std::sync::Mutex<HashMap<String, SelfCheckRecord>>,
}

impl SelfCheck {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn try_reserve(&self, plugin: Option<&str>, account_id: Option<&str>) -> bool {
        let mut running = lock_unpoisoned(&self.running);
        if plugin.is_some_and(|p| running.plugins.contains(p))
            || account_id.is_some_and(|a| running.accounts.contains(a))
        {
            return false;
        }
        if let Some(p) = plugin {
            running.plugins.insert(p.to_owned());
        }
        if let Some(a) = account_id {
            running.accounts.insert(a.to_owned());
        }
        true
    }

    fn release(&self, plugin: Option<&str>, account_id: Option<&str>) {
        let mut running = lock_unpoisoned(&self.running);
        if let Some(p) = plugin {
            running.plugins.remove(p);
        }
        if let Some(a) = account_id {
            running.accounts.remove(a);
        }
    }

    /// Whether a check of `plugin` is running now.
    pub(crate) async fn running(&self, plugin: &str) -> bool {
        lock_unpoisoned(&self.running).plugins.contains(plugin)
    }

    /// Current or latest explicit self-check state for `account_id`.
    pub(crate) fn account_state(&self, account_id: &str) -> Option<AccountSelfCheck> {
        let checking = lock_unpoisoned(&self.running).accounts.contains(account_id);
        let record = lock_unpoisoned(&self.account_results)
            .get(account_id)
            .cloned();
        if !checking && record.is_none() {
            return None;
        }
        Some(AccountSelfCheck {
            checking,
            status: record.as_ref().map(|r| r.status.clone()),
            message: record.as_ref().and_then(|r| r.message.clone()),
            checked_at: record.as_ref().map(|r| r.checked_at),
            latency_ms: record.as_ref().and_then(|r| r.latency_ms),
        })
    }

    /// Moves any stored self-check result when an account id is renamed.
    pub(crate) fn rename_account(&self, old_id: &str, new_id: &str) {
        let mut results = lock_unpoisoned(&self.account_results);
        if let Some(record) = results.remove(old_id) {
            results.insert(new_id.to_owned(), record);
        }
    }

    /// Drops a stored `auth_required` per-account self-check result once that account logs in.
    pub(crate) fn clear_account_auth_required(&self, account_id: &str) -> bool {
        let mut results = lock_unpoisoned(&self.account_results);
        if results
            .get(account_id)
            .is_some_and(|record| record.status == "auth_required")
        {
            results.remove(account_id);
            return true;
        }
        false
    }

    /// Clears stale `auth_required` self-check banners for the account and its plugin whenever a
    /// sign-in finishes with `ok == true`.
    pub(crate) fn watch(
        self: &Arc<Self>,
        bus: Arc<EventBus>,
        cli_runs: Arc<CliRuns>,
        accounts: Arc<Accounts>,
    ) {
        let mut events = bus.subscribe();
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                if let EventKind::AccountLoginFinished { id, ok: true, .. } = &event.kind {
                    if this.clear_account_auth_required(id) {
                        let _ = bus
                            .publish(EventKind::AccountQuotaUpdated { id: id.clone() })
                            .await;
                    }
                    if let Ok(account) = accounts.store().get_account(id).await
                        && cli_runs.clear_auth_required(&account.provider)
                    {
                        let _ = bus
                            .publish(EventKind::PluginChanged {
                                name: account.provider,
                            })
                            .await;
                    }
                }
            }
        });
    }

    /// Starts an end-to-end check of `driver`'s CLI in the background; false when one is
    /// already running for it (or for its preferred account) or the CLI reports no version to
    /// record against.
    pub(crate) async fn start(
        self: &Arc<Self>,
        bus: Arc<EventBus>,
        runs: Arc<CliRuns>,
        accounts: Arc<Accounts>,
        driver: Arc<dyn Driver>,
        model: Option<String>,
    ) -> bool {
        let plugin = driver.name().to_owned();
        let Some(located) = driver.cli_status().await.and_then(|status| status.located) else {
            return false;
        };
        let Some(version) = located.version else {
            return false;
        };
        let path = located.path.display().to_string();
        let account_id = accounts.preferred_account_id(&plugin).await;
        if !self.try_reserve(Some(&plugin), account_id.as_deref()) {
            return false;
        }
        let guard = CheckGuard {
            check: self.clone(),
            plugin: Some(plugin.clone()),
            account_id: account_id.clone(),
        };
        if let Some(aid) = &account_id {
            let _ = bus
                .publish(EventKind::AccountQuotaUpdated { id: aid.clone() })
                .await;
        }
        let this = self.clone();
        let _ = bus
            .publish(EventKind::PluginChanged {
                name: plugin.clone(),
            })
            .await;
        tokio::spawn(async move {
            let _guard = guard;
            let record = check(
                runs,
                accounts,
                driver,
                path,
                version,
                account_id.clone(),
                model,
            )
            .await;
            drop(_guard);
            if let Some(aid) = account_id {
                lock_unpoisoned(&this.account_results).insert(aid.clone(), record);
                let _ = bus
                    .publish(EventKind::AccountQuotaUpdated { id: aid })
                    .await;
            }
            let _ = bus.publish(EventKind::PluginChanged { name: plugin }).await;
        });
        true
    }

    /// Starts an end-to-end check targeting a specific `account_id` in the background.
    pub(crate) async fn start_for_account(
        self: &Arc<Self>,
        bus: Arc<EventBus>,
        runs: Arc<CliRuns>,
        accounts: Arc<Accounts>,
        driver: Arc<dyn Driver>,
        account_id: String,
        model: Option<String>,
    ) -> bool {
        let plugin = driver.name().to_owned();
        let Some(located) = driver.cli_status().await.and_then(|status| status.located) else {
            return false;
        };
        let Some(version) = located.version else {
            return false;
        };
        if !self.try_reserve(None, Some(&account_id)) {
            return false;
        }
        let guard = CheckGuard {
            check: self.clone(),
            plugin: None,
            account_id: Some(account_id.clone()),
        };
        let path = located.path.display().to_string();
        let this = self.clone();
        let _ = bus
            .publish(EventKind::AccountQuotaUpdated {
                id: account_id.clone(),
            })
            .await;
        tokio::spawn(async move {
            let _guard = guard;
            let record = check(
                runs,
                accounts,
                driver,
                path,
                version,
                Some(account_id.clone()),
                model,
            )
            .await;
            drop(_guard);
            lock_unpoisoned(&this.account_results).insert(account_id.clone(), record);
            let _ = bus
                .publish(EventKind::AccountQuotaUpdated { id: account_id })
                .await;
            let _ = bus.publish(EventKind::PluginChanged { name: plugin }).await;
        });
        true
    }
}

fn record_outcome(
    runs: &CliRuns,
    plugin: &str,
    path: &str,
    version: &str,
    status: &str,
    message: Option<&str>,
    latency_ms: Option<u64>,
) -> SelfCheckRecord {
    runs.record_self_check(plugin, path, version, status, message, latency_ms);
    SelfCheckRecord {
        status: status.to_owned(),
        message: message
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(500).collect()),
        checked_at: Utc::now(),
        latency_ms,
    }
}

async fn check(
    runs: Arc<CliRuns>,
    accounts: Arc<Accounts>,
    driver: Arc<dyn Driver>,
    path: String,
    version: String,
    target_account: Option<String>,
    model: Option<String>,
) -> SelfCheckRecord {
    let started = Instant::now();
    let plugin = driver.name().to_owned();
    let cwd = std::env::temp_dir().join(format!("crossagents-self-check-{}", uuid::Uuid::new_v4()));
    if let Err(err) = std::fs::create_dir_all(&cwd) {
        tracing::warn!(%plugin, error = %err, "cannot make a directory for the self-check");
        return record_outcome(
            &runs,
            &plugin,
            &path,
            &version,
            "failed",
            Some(&format!("无法创建临时目录：{err}")),
            Some(started.elapsed().as_millis() as u64),
        );
    }

    let account_id = match target_account {
        Some(id) => Some(id),
        None => accounts.preferred_account_id(&plugin).await,
    };
    let config = match &account_id {
        Some(id) => serde_json::json!({ "account": id }),
        None => serde_json::json!({}),
    };
    let now = Utc::now();
    let agent = Agent {
        id: AgentId::new(),
        name: "self-check".into(),
        name_source: NameSource::Chosen,
        plugin: plugin.clone(),
        driver: None,
        model,
        home: PathBuf::from(&cwd),
        cwd: cwd.clone(),
        config,
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: None,
    };

    if let Err(err) = accounts.verify_session_exit(&agent).await {
        let msg = err.to_string();
        let _ = std::fs::remove_dir_all(&cwd);
        return record_outcome(
            &runs,
            &plugin,
            &path,
            &version,
            "network_error",
            Some(&msg),
            Some(started.elapsed().as_millis() as u64),
        );
    }

    let env = match accounts.agent_env(&agent).await {
        Ok(env) => env,
        Err(err) => {
            let msg = err.to_string();
            let status = classify_self_check_error(&msg);
            let _ = std::fs::remove_dir_all(&cwd);
            return record_outcome(
                &runs,
                &plugin,
                &path,
                &version,
                status,
                Some(&msg),
                Some(started.elapsed().as_millis() as u64),
            );
        }
    };

    // The exit probe above measures the proxy's exit, not where a model request ends up: on a
    // relay account the request goes to the relay, whose own exit decides. What is said comes
    // from the account, never from a settings file or the hub's environment.
    let relay_warning = match &account_id {
        Some(id) => accounts
            .store()
            .get_account(id)
            .await
            .ok()
            .and_then(|account| relay_warning(&account)),
        None => None,
    };

    let (events, mut rx) = mpsc::unbounded_channel();
    let window_store = accounts.store().clone();
    let window_plugin = plugin.clone();
    let window_account = account_id.clone().unwrap_or_default();
    let window_launch_model = agent.model.clone().filter(|m| !m.is_empty());
    let spec = SessionSpec {
        agent,
        mcp_servers: Vec::new(),
        permission: PermissionPolicy::Deny,
        permissions: None,
        command: None,
        instructions: None,
        env,
        events,
        context_windows: Default::default(),
    };

    let watcher = tokio::spawn(async move {
        let mut reply_text = String::new();
        let mut errors: Vec<String> = Vec::new();
        while let Some(event) = rx.recv().await {
            match event.kind {
                SessionEventKind::Output { text, .. } => {
                    reply_text.push_str(&text);
                }
                SessionEventKind::Error { message } => {
                    errors.push(message);
                }
                SessionEventKind::ContextWindow { model, size } if size > 0 => {
                    let mut names = vec![model.clone()];
                    if let Some(launch) = window_launch_model.as_ref().filter(|m| **m != model) {
                        names.push(launch.clone());
                    }
                    for name in names {
                        if let Err(err) = window_store
                            .record_context_window(&window_plugin, &window_account, &name, size)
                            .await
                        {
                            tracing::warn!(error = %err, "cannot record context window");
                        }
                    }
                }
                SessionEventKind::Exited {
                    message,
                    cause,
                    code,
                } if (cause == Some(ExitCause::Crashed) || code.is_some_and(|c| c != 0))
                    && !message.trim().is_empty() =>
                {
                    errors.push(message);
                }
                _ => {}
            }
        }
        (reply_text, errors)
    });

    let failure = match driver.open(spec).await {
        Ok(session) => {
            let failure =
                match tokio::time::timeout(TURN_TIMEOUT, session.prompt("Reply with OK.")).await {
                    Ok(Ok(_)) => None,
                    Ok(Err(err)) => Some(err.to_string()),
                    Err(_) => {
                        let _ = session.interrupt().await;
                        Some("自检超时：未在 60 秒内收到模型回复".into())
                    }
                };
            session.shutdown().await;
            drop(session);
            failure
        }
        Err(err) => Some(err.to_string()),
    };

    let (reply_text, errors) = tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let error_reason = failure
        .or_else(|| errors.into_iter().next())
        .or_else(|| output_error_reason(&reply_text).map(str::to_owned));

    let record = if let Some(reason) = error_reason {
        let status = classify_self_check_error(&reason);
        tracing::info!(%plugin, status, reason = %reason, "self-check finished with error");
        record_outcome(
            &runs,
            &plugin,
            &path,
            &version,
            status,
            Some(&reason),
            Some(elapsed_ms),
        )
    } else if reply_text.trim().is_empty() {
        tracing::info!(%plugin, "self-check ended without assistant output");
        record_outcome(
            &runs,
            &plugin,
            &path,
            &version,
            "failed",
            Some("CLI 未返回有效回复：请检查账号登录、额度或代理配置"),
            Some(elapsed_ms),
        )
    } else {
        let message = match &relay_warning {
            Some(warning) => format!("已收到模型回复。{warning}"),
            None => "已收到模型回复".to_owned(),
        };
        record_outcome(
            &runs,
            &plugin,
            &path,
            &version,
            "ok",
            Some(message.as_str()),
            Some(elapsed_ms),
        )
    };

    let _ = std::fs::remove_dir_all(&cwd);
    record
}

fn classify_self_check_error(message: &str) -> &'static str {
    let lower = message.to_lowercase();
    if lower.contains("直连保护")
        || lower.contains("国内 ip")
        || lower.contains("国内ip")
    {
        return "network_error";
    }
    const AUTH_WORDS: &[&str] = &[
        "not logged in",
        "please log in",
        "please set an auth",
        "authentication",
        "unauthorized",
        "invalid api key",
        "api key",
        "api_key",
        "credential",
        "sign in",
        "sign-in",
        "/login",
        "401",
        "403",
        "login",
    ];
    if AUTH_WORDS.iter().any(|w| lower.contains(w)) {
        return "auth_required";
    }
    const QUOTA_WORDS: &[&str] = &[
        "429",
        "rate limit",
        "rate_limit",
        "quota",
        "usage limit",
        "credit balance",
        "billing",
        "insufficient",
    ];
    if QUOTA_WORDS.iter().any(|w| lower.contains(w)) {
        return "quota_error";
    }
    const NET_WORDS: &[&str] = &[
        "network",
        "timed out",
        "timeout",
        "超时",
        "connection",
        "dns",
        "econn",
        "proxy",
        "certificate",
        "tls",
        "502",
        "503",
        "overloaded",
    ];
    if NET_WORDS.iter().any(|w| lower.contains(w)) {
        return "network_error";
    }
    if protocol_failure(message) {
        return "protocol_failed";
    }
    "failed"
}

/// The note a self-check on a relay account carries: the model request goes to the relay (its
/// host is named, nothing else of the address), so the exit the check measured is the proxy's
/// own, not the one the relay's upstream sees. `None` for an account with a login of its own.
fn relay_warning(account: &Account) -> Option<String> {
    let api = account.api.as_ref()?;
    let place = api.host().unwrap_or_else(|| "中转".to_owned());
    let local = if api.is_loopback() {
        "这是本机中转（如 cc switch），"
    } else {
        ""
    };
    Some(format!(
        "模型请求发往中转账号的 {place}：{local}中转程序的上游出口不受 CrossAgents 代理控制，\
         本次自检测到的出口 IP 只是代理本身的，不代表模型请求的实际出口。"
    ))
}

fn output_error_reason(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    const OUTPUT_ERRORS: &[&str] = &[
        "not logged in",
        "please log in",
        "please run /login",
        "please set an auth",
        "authentication required",
        "invalid api key",
        "credit balance is too low",
        "exceeded your current quota",
        "you have hit your usage limit",
    ];
    OUTPUT_ERRORS
        .iter()
        .any(|w| lower.contains(w))
        .then_some(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossagents_core::Store as _;

    #[tokio::test]
    async fn a_plugin_without_a_cli_is_not_checked() {
        struct NoCli;
        #[async_trait::async_trait]
        impl Driver for NoCli {
            fn name(&self) -> &str {
                "acp"
            }
            fn kind(&self) -> crossagents_core::DriverKind {
                crossagents_core::DriverKind::AcpGeneric
            }
            fn capabilities(&self) -> crossagents_core::Capabilities {
                Default::default()
            }
            fn models(&self) -> Vec<String> {
                Vec::new()
            }
            async fn open(
                &self,
                _spec: SessionSpec,
            ) -> Result<Box<dyn crossagents_core::DriverSession>, crossagents_core::CoreError>
            {
                unreachable!()
            }
        }
        let store = Arc::new(
            crossagents_store_sqlite::SqliteStore::open_in_memory()
                .await
                .unwrap(),
        );
        let bus = Arc::new(EventBus::new(store as Arc<dyn crossagents_core::Store>));
        let accounts = Arc::new(Accounts::new(bus.clone(), Vec::new(), std::env::temp_dir()));
        let check = Arc::new(SelfCheck::new());
        assert!(
            !check
                .start(
                    bus,
                    Arc::new(CliRuns::in_memory()),
                    accounts,
                    Arc::new(NoCli),
                    None,
                )
                .await
        );
        assert!(!check.running("acp").await);
    }

    #[tokio::test]
    async fn login_finished_clears_stale_auth_required_in_self_check_and_cli_runs() {
        let store = Arc::new(
            crossagents_store_sqlite::SqliteStore::open_in_memory()
                .await
                .unwrap(),
        );
        let account = crossagents_core::Account {
            id: "qoder-work".into(),
            provider: "qoder".into(),
            label: "qoder-work".into(),
            home: PathBuf::from("/tmp/qoder-work"),
            api: None,
            egress: None,
            proxy: None,
            created_at: Utc::now(),
        };
        store.insert_account(&account).await.unwrap();
        let bus = Arc::new(EventBus::new(store as Arc<dyn crossagents_core::Store>));
        let accounts = Arc::new(Accounts::new(bus.clone(), Vec::new(), std::env::temp_dir()));
        let runs = Arc::new(CliRuns::in_memory());
        runs.record_self_check(
            "qoder",
            "/usr/local/bin/qodercli",
            "1.1.101",
            "auth_required",
            Some("Not logged in"),
            Some(150),
        );
        let check = Arc::new(SelfCheck::new());
        check.account_results.lock().unwrap().insert(
            account.id.clone(),
            SelfCheckRecord {
                status: "auth_required".into(),
                message: Some("Not logged in".into()),
                checked_at: Utc::now(),
                latency_ms: Some(150),
            },
        );

        let mut events = bus.subscribe();
        check.watch(bus.clone(), runs.clone(), accounts);
        tokio::task::yield_now().await;
        bus.publish(EventKind::AccountLoginFinished {
            id: account.id.clone(),
            ok: true,
            message: None,
        })
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            let mut saw_plugin_changed = false;
            while !saw_plugin_changed {
                if let Ok(ev) = events.recv().await
                    && matches!(ev.kind, EventKind::PluginChanged { ref name } if name == "qoder")
                {
                    saw_plugin_changed = true;
                }
            }
        })
        .await
        .expect("plugin.changed should be emitted when cli_runs auth_required clears");

        assert!(check.account_state(&account.id).is_none());
        assert!(
            runs.standing("qoder", "/usr/local/bin/qodercli", "1.1.101", false)
                .self_check
                .is_none()
        );
    }

    fn relay(base_url: &str) -> Account {
        Account {
            api: Some(crossagents_core::AccountApi {
                base_url: base_url.to_owned(),
                key_hint: Some("wxyz".into()),
                models: Vec::new(),
            }),
            egress: None,
            proxy: None,
            id: "relay".into(),
            provider: "claude".into(),
            label: "relay".into(),
            home: PathBuf::from("/accounts/relay"),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn a_relay_account_is_warned_by_its_host_without_echoing_the_rest_of_its_url() {
        let warning = relay_warning(&relay("http://user:pw-secret@relay.example.com:8443/v1?key=abc-secret"))
            .expect("a relay account must be warned about");
        assert!(warning.contains("relay.example.com"), "{warning}");
        assert!(!warning.contains("本机中转"), "{warning}");
        for hidden in ["pw-secret", "abc-secret", "8443", "/v1"] {
            assert!(!warning.contains(hidden), "warning leaks {hidden:?}: {warning}");
        }
    }

    #[test]
    fn a_loopback_relay_says_it_is_local_and_a_login_account_is_not_warned() {
        let warning = relay_warning(&relay("http://127.0.0.1:15721/v1")).unwrap();
        assert!(warning.contains("本机中转"), "{warning}");
        let mut login = relay("https://relay.example.com");
        login.api = None;
        assert!(relay_warning(&login).is_none());
    }

    #[tokio::test]
    async fn atomic_reservation_blocks_concurrent_plugin_and_account_checks() {
        let check = Arc::new(SelfCheck::new());
        assert!(check.try_reserve(Some("codex"), Some("acct-1")));
        assert!(!check.try_reserve(None, Some("acct-1")));
        assert!(!check.try_reserve(Some("codex"), Some("acct-2")));
        assert!(check.try_reserve(None, Some("acct-2")));
        assert!(check.running("codex").await);
        assert!(check.account_state("acct-1").is_some_and(|s| s.checking));

        check.release(Some("codex"), Some("acct-1"));
        assert!(!check.running("codex").await);
        assert!(check.try_reserve(None, Some("acct-1")));
        assert!(!check.try_reserve(Some("codex"), Some("acct-1")));
        check.release(None, Some("acct-1"));
        check.release(None, Some("acct-2"));
    }

    #[tokio::test]
    async fn poisoned_mutexes_recover_without_panicking() {
        let check = Arc::new(SelfCheck::new());
        let cloned = check.clone();
        let _ = std::thread::spawn(move || {
            let _g1 = cloned.running.lock().unwrap();
            let _g2 = cloned.account_results.lock().unwrap();
            panic!("poison both mutexes");
        })
        .join();

        assert!(!check.running("codex").await);
        assert!(check.account_state("acct-1").is_none());
        assert!(!check.clear_account_auth_required("acct-1"));
        check.rename_account("a", "b");
        assert!(check.try_reserve(Some("codex"), Some("acct-1")));
        check.release(Some("codex"), Some("acct-1"));
    }
}
