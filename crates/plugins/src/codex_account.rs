//! Codex accounts: login state and plan from `auth.json`, live quota from
//! the ChatGPT usage endpoint, token use from Codex's own session logs. Every account has a
//! `CODEX_HOME` of CrossAgents' own; the person's `~/.codex` is never used.
//!
//! A relay account (`Account::api`) is a custom model provider: the driver points Codex at the
//! account's base URL and Codex reads the key from the environment (`CROSSAGENTS_RELAY_KEY`),
//! never from an argument. "Logged in" means the key is set; there is no plan or quota.
//!
//! Tokens are read from `auth.json` and used only for the usage request; they are never
//! returned, logged or refreshed here (Codex refreshes them itself when it runs).

mod scan;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeZone, Utc};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, Credits, DataSource, EgressPolicy,
    LoginCommand, ModelInfo, RateWindow, SessionUsage, mask_email,
};
use serde_json::Value;

use scan::{ScanEntry, latest_snapshot, scan_file, scan_requests, session_files};

pub const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const LIVE_TTL: Duration = Duration::from_secs(60);

pub struct CodexAccounts {
    usage_url: String,
    live: crate::status_cache::ProxyAwareTtlCache<AccountStatus>,
    api_models: crate::status_cache::ProxyAwareTtlCache<Vec<ModelInfo>>,
    /// Parsed session logs by path, valid while size and mtime are unchanged.
    scanned: Mutex<HashMap<PathBuf, ScanEntry>>,
    /// The same logs with every request timed (see [`scan_requests`]), for the usage series.
    /// Read whole, so kept apart from `scanned`, which serves [`Self::sessions`] cheaply.
    detailed: Mutex<HashMap<PathBuf, ScanEntry>>,
}

impl Default for CodexAccounts {
    fn default() -> Self {
        Self::with_usage_url(USAGE_URL)
    }
}

impl CodexAccounts {
    /// `usage_url` is configurable so tests can point it at a local server.
    pub fn with_usage_url(usage_url: impl Into<String>) -> Self {
        Self {
            usage_url: usage_url.into(),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            api_models: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            scanned: Mutex::default(),
            detailed: Mutex::default(),
        }
    }
}

/// The parts of `auth.json` we use. Secrets stay inside this struct.
struct Auth {
    mode: Option<String>,
    api_key: bool,
    access_token: Option<String>,
    account_id: Option<String>,
    claims: Value,
}

impl Auth {
    fn read(home: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(home.join("auth.json")).ok()?;
        let json: Value = serde_json::from_str(&text).ok()?;
        let tokens = &json["tokens"];
        let claims = tokens["id_token"]
            .as_str()
            .and_then(jwt_claims)
            .unwrap_or(Value::Null);
        Some(Self {
            mode: json["auth_mode"].as_str().map(str::to_owned),
            api_key: json["OPENAI_API_KEY"]
                .as_str()
                .is_some_and(|k| !k.is_empty()),
            access_token: tokens["access_token"].as_str().map(str::to_owned),
            account_id: tokens["account_id"].as_str().map(str::to_owned),
            claims,
        })
    }

    fn openai_claim(&self, key: &str) -> Option<&Value> {
        self.claims
            .get("https://api.openai.com/auth")
            .and_then(|c| c.get(key))
            .filter(|v| !v.is_null())
    }

    fn access_token_expired(&self) -> bool {
        let exp = self
            .access_token
            .as_deref()
            .and_then(jwt_claims)
            .and_then(|c| c["exp"].as_i64());
        exp.is_some_and(|exp| exp <= Utc::now().timestamp())
    }
}

/// The payload of a JWT, without verifying it (we only read our own local file).
fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn epoch(secs: Option<i64>) -> Option<DateTime<Utc>> {
    secs.and_then(|s| Utc.timestamp_opt(s, 0).single())
}

fn parse_time(value: &Value) -> Option<DateTime<Utc>> {
    let s = value.as_str()?;
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .ok()
}

fn credits(value: &Value) -> Option<Credits> {
    if !value.is_object() {
        return None;
    }
    Some(Credits {
        has_credits: value["has_credits"].as_bool().unwrap_or(false),
        unlimited: value["unlimited"].as_bool().unwrap_or(false),
        balance: value["balance"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| value["balance"].as_f64().map(|b| b.to_string())),
    })
}

/// Rate windows from the live usage response.
fn live_windows(rate_limit: &Value) -> Vec<RateWindow> {
    [
        ("primary", "primary_window"),
        ("secondary", "secondary_window"),
    ]
    .into_iter()
    .filter_map(|(name, key)| {
        let w = rate_limit.get(key).filter(|w| w.is_object())?;
        Some(RateWindow {
            name: name.into(),
            used_percent: w["used_percent"].as_f64().unwrap_or(0.0),
            window_seconds: w["limit_window_seconds"].as_u64(),
            resets_at: epoch(w["reset_at"].as_i64()),
            remaining: None,
            total: None,
        })
    })
    .collect()
}

/// Rate windows from a session log's `rate_limits` snapshot.
fn snapshot_windows(rate_limits: &Value) -> Vec<RateWindow> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| {
            let w = rate_limits.get(name).filter(|w| w.is_object())?;
            Some(RateWindow {
                name: name.into(),
                used_percent: w["used_percent"].as_f64().unwrap_or(0.0),
                window_seconds: w["window_minutes"].as_u64().map(|m| m * 60),
                resets_at: epoch(w["resets_at"].as_i64()),
                remaining: None,
                total: None,
            })
        })
        .collect()
}

// session log scanning lives in `scan.rs`

impl CodexAccounts {
    async fn live_status(
        &self,
        auth: &Auth,
        proxy: Option<&str>,
        egress: Option<EgressPolicy>,
    ) -> Result<Value, String> {
        let token = auth
            .access_token
            .as_deref()
            .ok_or("no ChatGPT login (API-key accounts have no quota to show)")?;
        let is_loopback = self.usage_url.starts_with("http://127.0.0.1")
            || self.usage_url.starts_with("http://localhost")
            || self.usage_url.starts_with("http://[::1]");
        let http = if is_loopback {
            crate::http_client_direct(Duration::from_secs(10), None)?
        } else {
            crate::http_client_for_egress_async(
                proxy,
                egress.unwrap_or(EgressPolicy::AllowDirect),
                Duration::from_secs(10),
                None,
            )
            .await?
        };
        let mut request = http.get(&self.usage_url).bearer_auth(token).header(
            "user-agent",
            concat!("crossagents/", env!("CARGO_PKG_VERSION")),
        );
        if let Some(account) = &auth.account_id {
            request = request.header("chatgpt-account-id", account);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("cannot reach ChatGPT: {e}"))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err("the login has expired; log in again or run any Codex session".into());
        }
        if !status.is_success() {
            return Err(format!("usage request failed: HTTP {status}"));
        }
        response
            .json()
            .await
            .map_err(|e| format!("unexpected usage response: {e}"))
    }
}

#[async_trait]
impl AccountProvider for CodexAccounts {
    fn name(&self) -> &str {
        "codex"
    }

    fn default_home(&self) -> Option<PathBuf> {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home).join(".codex"))
    }

    fn user_homes(&self) -> Vec<PathBuf> {
        let mut homes: Vec<PathBuf> = self.default_home().into_iter().collect();
        if let Some(home) = std::env::var_os("CODEX_HOME") {
            homes.push(PathBuf::from(home));
        }
        homes
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some(status) = crate::api_status(account) {
            return status;
        }
        let mut status = AccountStatus {
            logged_in: false,
            auth_mode: None,
            email: None,
            plan: None,
            subscription_until: None,
            rate_limits: Vec::new(),
            limit_reached: false,
            credits: None,
            limits: Vec::new(),
            reset_credits: Vec::new(),
            source: None,
            as_of: None,
            note: None,
            login_unknown: false,
        };
        let Some(auth) = Auth::read(&account.home) else {
            status.note = Some(format!(
                "not logged in (no {})",
                account.home.join("auth.json").display()
            ));
            return status;
        };
        status.logged_in = auth.access_token.is_some() || auth.api_key;
        status.auth_mode = auth.mode.clone().or(Some(
            if auth.api_key { "api_key" } else { "chatgpt" }.to_owned(),
        ));
        status.email = auth.claims["email"].as_str().map(mask_email);
        status.plan = auth
            .openai_claim("chatgpt_plan_type")
            .and_then(Value::as_str)
            .map(str::to_owned);
        status.subscription_until = auth
            .openai_claim("chatgpt_subscription_active_until")
            .and_then(parse_time);

        if let Some(cached) = self.live.get(account) {
            return cached;
        }

        let live = if auth.access_token_expired() {
            Err("the login has expired; log in again or run any Codex session".to_owned())
        } else {
            self.live_status(&auth, account.proxy.as_deref(), account.egress)
                .await
        };
        match live {
            Ok(usage) => {
                if let Some(plan) = usage["plan_type"].as_str() {
                    status.plan = Some(plan.to_owned());
                }
                status.rate_limits = live_windows(&usage["rate_limit"]);
                status.limit_reached = usage["rate_limit"]["limit_reached"]
                    .as_bool()
                    .unwrap_or(false);
                status.credits = credits(&usage["credits"]);
                status.source = Some(DataSource::Live);
                status.as_of = Some(Utc::now());
                self.live.insert(account, status.clone());
            }
            Err(reason) => {
                let home = account.home.clone();
                let snapshot = tokio::task::spawn_blocking(move || latest_snapshot(&home))
                    .await
                    .ok()
                    .flatten();
                match snapshot {
                    Some((at, limits)) => {
                        status.rate_limits = snapshot_windows(&limits);
                        status.credits = credits(&limits["credits"]);
                        if let Some(plan) = limits["plan_type"].as_str() {
                            status.plan = Some(plan.to_owned());
                        }
                        status.limit_reached = !limits["rate_limit_reached_type"].is_null();
                        status.source = Some(DataSource::Snapshot);
                        status.as_of = Some(at);
                        status.note = Some(format!("{reason}; showing the last recorded quota"));
                    }
                    None => status.note = Some(reason),
                }
            }
        }
        status
    }

    async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        let files = session_files(&account.home);
        let mut result = Vec::with_capacity(files.len());
        let mut to_scan = Vec::new();
        {
            let cache = crate::lock_unpoisoned(&self.scanned);
            for path in files {
                let Ok(meta) = path.metadata() else { continue };
                let (modified, len) = (
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                );
                match cache.get(&path) {
                    Some((m, l, usage)) if *m == modified && *l == len => {
                        result.extend(usage.clone());
                    }
                    _ => to_scan.push((path, modified, len)),
                }
            }
        }
        let scanned = tokio::task::spawn_blocking(move || {
            to_scan
                .into_iter()
                .map(|(path, modified, len)| {
                    let usage = scan_file(&path).usage;
                    (path, modified, len, usage)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| CoreError::Storage(format!("cannot scan Codex sessions: {e}")))?;
        let mut cache = crate::lock_unpoisoned(&self.scanned);
        for (path, modified, len, usage) in scanned {
            result.extend(usage.clone());
            cache.insert(path, (modified, len, usage));
        }
        result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        Ok(result)
    }

    /// The same sessions with each request timed (see [`scan_requests`]). These logs are read
    /// whole, so this has its own cache and leaves [`Self::sessions`] fast.
    async fn usage_sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        let files = session_files(&account.home);
        let mut result = Vec::with_capacity(files.len());
        let mut to_scan = Vec::new();
        {
            let cache = crate::lock_unpoisoned(&self.detailed);
            for path in files {
                let Ok(meta) = path.metadata() else { continue };
                let (modified, len) = (
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                );
                match cache.get(&path) {
                    Some((m, l, usage)) if *m == modified && *l == len => {
                        result.extend(usage.clone());
                    }
                    _ => to_scan.push((path, modified, len)),
                }
            }
        }
        let scanned = tokio::task::spawn_blocking(move || {
            to_scan
                .into_iter()
                .map(|(path, modified, len)| {
                    let usage = scan_requests(&path);
                    (path, modified, len, usage)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| CoreError::Storage(format!("cannot scan Codex sessions: {e}")))?;
        let mut cache = crate::lock_unpoisoned(&self.detailed);
        for (path, modified, len, usage) in scanned {
            result.extend(usage.clone());
            cache.insert(path, (modified, len, usage));
        }
        result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        Ok(result)
    }

    /// The models Codex itself lists for this login (`models_cache.json`, refreshed by
    /// Codex), or auto-discovered models for a relay account.
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        if account.api.is_some() {
            if let Some(cached) = self.api_models.get(account) {
                return cached;
            }
            if let Some(models) = crate::api_models(account).await {
                self.api_models.insert(account, models.clone());
                return models;
            }
        }
        let Ok(text) = std::fs::read_to_string(account.home.join("models_cache.json")) else {
            return Vec::new();
        };
        let Ok(cache) = serde_json::from_str::<Value>(&text) else {
            return Vec::new();
        };
        let mut models: Vec<(i64, ModelInfo)> = cache["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["visibility"].as_str() == Some("list"))
            .filter_map(|m| {
                let id = m["slug"].as_str()?.to_owned();
                Some((
                    m["priority"].as_i64().unwrap_or(i64::MAX),
                    ModelInfo {
                        name: m["display_name"].as_str().unwrap_or(&id).to_owned(),
                        description: m["description"].as_str().map(str::to_owned),
                        context_window: m["context_window"].as_u64(),
                        credit_multiplier: None,
                        speeds: crossagents_drivers::codex_native::parse_model_speeds(m),
                        efforts: crossagents_drivers::codex_native::parse_model_efforts(m),
                        id,
                    },
                ))
            })
            .collect();
        models.sort_by_key(|(priority, _)| *priority);
        models.into_iter().map(|(_, m)| m).collect()
    }

    fn login_command(&self, account: &Account) -> LoginCommand {
        let (env, env_remove) = crate::login_env_with_proxy(
            vec![("CODEX_HOME".to_owned(), account.home.display().to_string())],
            account.proxy.as_deref(),
        );
        LoginCommand {
            command: vec![
                "npx".into(),
                "-y".into(),
                "@openai/codex".into(),
                "login".into(),
                "-c".into(),
                "check_for_update_on_startup=false".into(),
            ],
            env,
            env_remove,
            serves: None,
            opens_browser: false,
        }
    }

    fn forget_status(&self, account: &Account) {
        self.live.invalidate_home(&account.home);
        self.api_models.invalidate_home(&account.home);
    }

    fn manual_login(&self, account: &Account) -> Option<Vec<String>> {
        account
            .api
            .as_ref()
            .map(|_| vec!["中转账号没有登录步骤：在账号设置里填写或更换密钥".to_owned()])
    }

    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        let mut env = vec![("CODEX_HOME".to_owned(), account.home.display().to_string())];
        if let Some(api) = &account.api {
            // The driver turns the endpoint into a custom model provider; Codex reads the key
            // from this variable by name. Neither is ever an argument that carries the key.
            env.push((
                crossagents_core::RELAY_BASE_URL_ENV.to_owned(),
                api.base_url.trim().to_owned(),
            ));
            if let Some(key) = crossagents_core::read_api_key(&account.home) {
                env.push((crossagents_core::RELAY_KEY_ENV.to_owned(), key));
            }
        }
        env
    }
}

#[cfg(test)]
pub(crate) mod tests;
