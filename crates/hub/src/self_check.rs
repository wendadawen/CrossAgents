//! "Check now" on a plugin's row: one real end-to-end session on its CLI using the
//! preferred account credentials and active network/proxy rules.
//!
//! `POST /v1/plugins/{name}/self-check` answers at once; the session runs in the background
//! in an empty temporary directory, with every permission denied, and waits for a non-empty
//! assistant reply before recording `ok`. Auth errors, quota limits, CN-direct blocks, timeouts,
//! and protocol errors are classified accurately instead of falsely marking the CLI `known_good`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentStatus, Driver, EventBus, EventKind, ExitCause, NameSource,
    PermissionPolicy, Role, SessionEventKind, SessionSpec,
};
use tokio::sync::{Mutex, mpsc};

use crate::accounts::Accounts;
use crate::cli_runs::{CliRuns, protocol_failure};

/// How long the one turn may take before the check gives up and marks a failure/timeout.
const TURN_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct SelfCheck {
    running: Mutex<HashSet<String>>,
}

impl SelfCheck {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a check of `plugin` is running now.
    pub async fn running(&self, plugin: &str) -> bool {
        self.running.lock().await.contains(plugin)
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
        let this = self.clone();
        let _ = bus
            .publish(EventKind::PluginChanged {
                name: plugin.clone(),
            })
            .await;
        tokio::spawn(async move {
            check(runs, accounts, driver, path, version, model).await;
            this.running.lock().await.remove(&plugin);
            let _ = bus.publish(EventKind::PluginChanged { name: plugin }).await;
        });
        true
    }
}

async fn check(
    runs: Arc<CliRuns>,
    accounts: Arc<Accounts>,
    driver: Arc<dyn Driver>,
    path: String,
    version: String,
    model: Option<String>,
) {
    let started = Instant::now();
    let plugin = driver.name().to_owned();
    let cwd = std::env::temp_dir().join(format!("crossagents-self-check-{}", uuid::Uuid::new_v4()));
    if let Err(err) = std::fs::create_dir_all(&cwd) {
        tracing::warn!(%plugin, error = %err, "cannot make a directory for the self-check");
        runs.record_self_check(
            &plugin,
            &path,
            &version,
            "failed",
            Some(&format!("无法创建临时目录：{err}")),
            Some(started.elapsed().as_millis() as u64),
        );
        return;
    }

    let account_id = accounts.preferred_account_id(&plugin).await;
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
        runs.record_self_check(
            &plugin,
            &path,
            &version,
            "network_error",
            Some(&msg),
            Some(started.elapsed().as_millis() as u64),
        );
        let _ = std::fs::remove_dir_all(&cwd);
        return;
    }

    let env = match accounts.agent_env(&agent).await {
        Ok(env) => env,
        Err(err) => {
            let msg = err.to_string();
            let status = classify_self_check_error(&msg);
            runs.record_self_check(
                &plugin,
                &path,
                &version,
                status,
                Some(&msg),
                Some(started.elapsed().as_millis() as u64),
            );
            let _ = std::fs::remove_dir_all(&cwd);
            return;
        }
    };

    let (events, mut rx) = mpsc::unbounded_channel();
    let spec = SessionSpec {
        agent,
        mcp_servers: Vec::new(),
        permission: PermissionPolicy::Deny,
        permissions: None,
        command: None,
        instructions: None,
        env,
        events,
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

    if let Some(reason) = error_reason {
        let status = classify_self_check_error(&reason);
        tracing::info!(%plugin, status, reason = %reason, "self-check finished with error");
        runs.record_self_check(
            &plugin,
            &path,
            &version,
            status,
            Some(&reason),
            Some(elapsed_ms),
        );
    } else if reply_text.trim().is_empty() {
        tracing::info!(%plugin, "self-check ended without assistant output");
        runs.record_self_check(
            &plugin,
            &path,
            &version,
            "failed",
            Some("CLI 未返回有效回复：请检查账号登录、额度或代理配置"),
            Some(elapsed_ms),
        );
    } else {
        runs.record_self_check(
            &plugin,
            &path,
            &version,
            "ok",
            Some("已收到模型回复"),
            Some(elapsed_ms),
        );
    }

    let _ = std::fs::remove_dir_all(&cwd);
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
}
