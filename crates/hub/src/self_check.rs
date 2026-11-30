//! "Check now" on a plugin's row: one real end-to-end session on its CLI using the
//! preferred account credentials and active network/proxy rules.
//!
//! `POST /v1/plugins/{name}/self-check` answers at once; the session runs in the background
//! in an empty temporary directory, with every permission denied, and waits for a non-empty
//! assistant reply before recording `ok`. Auth errors, quota limits, CN-direct blocks, timeouts,
//! and protocol errors are classified accurately instead of falsely marking the CLI `known_good`.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_api_types::AccountSelfCheck;
use crossagents_core::{
    Agent, AgentId, AgentStatus, Driver, EventBus, EventKind, ExitCause, NameSource,
    PermissionPolicy, Role, SessionEventKind, SessionSpec,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use crate::accounts::Accounts;
use crate::cli_runs::{CliRuns, SelfCheckRecord, protocol_failure};

/// How long the one turn may take before the check gives up and marks a failure/timeout.
const TURN_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct SelfCheck {
    running: Mutex<HashSet<String>>,
    account_running: std::sync::Mutex<HashSet<String>>,
    account_results: std::sync::Mutex<HashMap<String, SelfCheckRecord>>,
}

impl SelfCheck {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a check of `plugin` is running now.
    pub async fn running(&self, plugin: &str) -> bool {
        self.running.lock().await.contains(plugin)
    }

    /// Current or latest explicit self-check state for `account_id`.
    pub fn account_state(&self, account_id: &str) -> Option<AccountSelfCheck> {
        let checking = self.account_running.lock().unwrap().contains(account_id);
        let record = self
            .account_results
            .lock()
            .unwrap()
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
    pub fn rename_account(&self, old_id: &str, new_id: &str) {
        let mut results = self.account_results.lock().unwrap();
        if let Some(record) = results.remove(old_id) {
            results.insert(new_id.to_owned(), record);
        }
    }

    /// Drops a stored `auth_required` per-account self-check result once that account logs in.
    pub fn clear_account_auth_required(&self, account_id: &str) -> bool {
        let mut results = self.account_results.lock().unwrap();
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
    pub fn watch(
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
    /// already running for it or the CLI reports no version to record against.
    pub async fn start(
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
        if !self.running.lock().await.insert(plugin.clone()) {
            return false;
        }
        let path = located.path.display().to_string();
        let account_id = accounts.preferred_account_id(&plugin).await;
        if let Some(aid) = &account_id {
            self.account_running.lock().unwrap().insert(aid.clone());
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
            this.running.lock().await.remove(&plugin);
            if let Some(aid) = account_id {
                this.account_running.lock().unwrap().remove(&aid);
                this.account_results
                    .lock()
                    .unwrap()
                    .insert(aid.clone(), record);
                let _ = bus
                    .publish(EventKind::AccountQuotaUpdated { id: aid })
                    .await;
            }
            let _ = bus.publish(EventKind::PluginChanged { name: plugin }).await;
        });
        true
    }

    /// Starts an end-to-end check targeting a specific `account_id` in the background.
    pub async fn start_for_account(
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
        if !self
            .account_running
            .lock()
            .unwrap()
            .insert(account_id.clone())
        {
            return false;
        }
        let path = located.path.display().to_string();
        let this = self.clone();
        let _ = bus
            .publish(EventKind::AccountQuotaUpdated {
                id: account_id.clone(),
            })
            .await;
        tokio::spawn(async move {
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
            this.account_running.lock().unwrap().remove(&account_id);
            this.account_results
                .lock()
                .unwrap()
                .insert(account_id.clone(), record);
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
    let agent = Agent {
        node: None,
        id: AgentId::new(),
        name: "self-check".into(),
        name_source: NameSource::Chosen,
        plugin: plugin.clone(),
        driver: None,
        model,
        role: Role::Worker,
        home: PathBuf::from(&cwd),
        cwd: cwd.clone(),
        config,
        status: AgentStatus::Stopped,
        created_at: Utc::now(),
        profile: Default::default(),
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

    // The exit probe above measures the proxy's exit, not where a Claude model request ends up:
    // a loopback relay (cc switch) named in settings.json takes the request elsewhere.
    let relay_warning = (plugin == "claude")
        .then(|| {
            let settings = claude_settings_file(&env)
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| serde_json::from_str::<Value>(&text).ok());
            loopback_relay_warning(settings.as_ref(), |key| std::env::var(key).ok())
        })
        .flatten();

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
                } if cause == Some(ExitCause::Crashed) || code.is_some_and(|c| c != 0) => {
                    if !message.trim().is_empty() {
                        errors.push(message);
                    }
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
    if lower.contains("直连保护") || lower.contains("国内 ip") || lower.contains("国内ip") {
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

/// The `settings.json` Claude Code reads for a session with this environment: the account's
/// `CLAUDE_CONFIG_DIR` when the agent carries one, else the process's, else `~/.claude`.
fn claude_settings_file(env: &[(String, String)]) -> Option<PathBuf> {
    let config_dir = env
        .iter()
        .rev()
        .find(|(key, value)| key == "CLAUDE_CONFIG_DIR" && !value.trim().is_empty())
        .map(|(_, value)| PathBuf::from(value.trim()))
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))?;
    Some(config_dir.join("settings.json"))
}

/// The note a Claude self-check carries when `ANTHROPIC_BASE_URL` names a loopback relay (cc
/// switch and the like). The API override in `settings.json`'s `env` wins over the hub's own
/// environment, as it does in Claude Code. The URL is never echoed: it may carry credentials.
fn loopback_relay_warning(
    settings: Option<&Value>,
    process: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let nonempty = |raw: &str| {
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    let base = settings
        .and_then(|s| s.get("env"))
        .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
        .and_then(Value::as_str)
        .and_then(nonempty)
        .or_else(|| process("ANTHROPIC_BASE_URL").and_then(|raw| nonempty(&raw)))?;
    is_loopback_url(&base).then(|| {
        "模型请求经本机中转（ANTHROPIC_BASE_URL 指向 127.0.0.1 / localhost，如 cc switch）发出：\
         中转程序的上游出口不受 CrossAgents 代理控制，本次自检测到的出口 IP 只是代理本身的，\
         不代表模型请求的实际出口。"
            .to_owned()
    })
}

/// Whether an `http(s)://` URL names a loopback host (`localhost`, `127.x`, `::1`).
fn is_loopback_url(raw: &str) -> bool {
    let Some((_, rest)) = raw.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_port)| host_port);
    let host = match host_port.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host_port.split(':').next().unwrap_or_default(),
    };
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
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
            codebuddy_site: None,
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

    #[test]
    fn loopback_relay_in_settings_is_warned_without_echoing_its_url() {
        let settings = serde_json::json!({ "env": {
            "ANTHROPIC_BASE_URL": "http://user:pw-secret@127.0.0.1:15721/v1?key=abc-secret"
        } });
        let warning = loopback_relay_warning(Some(&settings), |_| None)
            .expect("a loopback relay must be warned about");
        assert!(warning.contains("cc switch"), "{warning}");
        for hidden in ["pw-secret", "abc-secret", "15721", "127.0.0.1:"] {
            assert!(
                !warning.contains(hidden),
                "warning leaks {hidden:?}: {warning}"
            );
        }
    }

    #[test]
    fn loopback_relay_from_process_environment_is_warned_when_settings_are_silent() {
        let warning = loopback_relay_warning(None, |key| {
            (key == "ANTHROPIC_BASE_URL").then(|| "http://localhost:8080".to_owned())
        });
        assert!(warning.is_some());
        let bracketed_v6 =
            loopback_relay_warning(None, |_| Some("http://[::1]:8080/anthropic".to_owned()));
        assert!(bracketed_v6.is_some());
    }

    #[test]
    fn remote_or_unset_api_base_is_not_warned() {
        let remote = serde_json::json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
        } });
        assert!(loopback_relay_warning(Some(&remote), |_| None).is_none());
        assert!(loopback_relay_warning(None, |_| None).is_none());
        // A host that merely starts with 127 is not loopback.
        assert!(!is_loopback_url("https://127.example.com/v1"));
        assert!(!is_loopback_url(
            "https://relay.example.com/?next=127.0.0.1"
        ));
    }

    #[test]
    fn settings_api_base_wins_over_the_process_environment() {
        // settings.json names a remote endpoint; the hub's loopback variable does not apply.
        let remote = serde_json::json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
        } });
        let warning =
            loopback_relay_warning(Some(&remote), |_| Some("http://127.0.0.1:15721".to_owned()));
        assert!(warning.is_none(), "{warning:?}");
    }

    #[test]
    fn claude_settings_follow_the_account_config_dir_then_the_default() {
        let env = vec![(
            "CLAUDE_CONFIG_DIR".to_owned(),
            "/accounts/claude-work".to_owned(),
        )];
        assert_eq!(
            claude_settings_file(&env),
            Some(PathBuf::from("/accounts/claude-work/settings.json"))
        );
        // The default login carries no CLAUDE_CONFIG_DIR and reads ~/.claude.
        let default = claude_settings_file(&[]).expect("home directory");
        assert!(
            default.ends_with(".claude/settings.json")
                || std::env::var_os("CLAUDE_CONFIG_DIR").is_some()
        );
    }
}
