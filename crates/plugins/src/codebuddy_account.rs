//! CodeBuddy accounts. The CLI keeps one login per user of the machine (under the user's
//! `AppData`, shared with the CodeBuddy IDE extension), so the account is that login;
//! `CODEBUDDY_CONFIG_DIR` (the default is `~/.codebuddy`) only moves settings and
//! transcripts. Login state and models come from the CLI's `initialize` answer, token use
//! and the credits each call cost from its transcripts under `projects/`. CodeBuddy bills in
//! credits: the plan and what is left come from the billing summary WorkBuddy shows (asked
//! with the login's token, which goes nowhere else), each model's multiplier from the model
//! list the CLI caches. Its CLI logs in only inside its TUI, so a login serves the CLI's web
//! UI locally (`--serve`) and the login is done on that page.
//!
//! There is exactly one account: the machine's own login. A second one is refused
//! ([`AccountProvider::multi_account`]).

mod parse;
mod transcripts;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, EgressPolicy, LoginCommand, ModelInfo,
    SessionUsage,
};
use crossagents_drivers::codebuddy_native;
use crossagents_drivers::locate::Cli;
use crossagents_drivers::process::system_proxy_env;
use serde_json::Value;

use parse::{
    apply_enterprise_quota_note, models_of, multipliers, read_initialize, read_summary,
};
use transcripts::{scan_transcript, transcript_files};

/// The CLI is asked at most this often per account.
const LIVE_TTL: Duration = Duration::from_secs(60);

/// Where the billing summary is asked, in order: the API of CodeBuddy logins in mainland
/// China and its fallback (the CLI's `CN_SAAS_CORE_API_*` origins). WorkBuddy calls the same
/// path with the same login.
const BILLING_ORIGINS: [&str; 2] = ["https://www.workbuddy.cn", "https://copilot.tencent.com"];
const BILLING_PATH: &str = "/billing/meter/get-user-resource-summary";
const BILLING_TIMEOUT: Duration = Duration::from_secs(15);

type ScanEntry = (SystemTime, u64, Option<SessionUsage>);
/// Cached status read alongside the discovered models.
type LiveEntry = (AccountStatus, Vec<ModelInfo>);

/// Cached `initialize` answer from the CodeBuddy CLI so routine quota refreshes can ask
/// `billing_summary` over HTTP without cold-spawning a `codebuddy -p` process every minute.
#[derive(Clone)]
struct InitCache {
    init: Value,
    models: Vec<ModelInfo>,
}

enum CliLookup {
    /// Look up the CLI on demand so an install while the hub runs is picked up.
    Live(Option<Cli>),
    /// A fixed command (or `None` to simulate an uninstalled CLI) for tests.
    Fixed(Option<Vec<String>>),
}

pub struct CodebuddyAccounts {
    /// How to run the CLI.
    command: CliLookup,
    live: crate::status_cache::ProxyAwareTtlCache<LiveEntry>,
    init_cache: Mutex<HashMap<PathBuf, InitCache>>,
    scanned: Mutex<HashMap<PathBuf, ScanEntry>>,
}

impl Default for CodebuddyAccounts {
    fn default() -> Self {
        Self {
            command: CliLookup::Live(crate::builtin::cli("codebuddy")),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            init_cache: Mutex::default(),
            scanned: Mutex::default(),
        }
    }
}

impl CodebuddyAccounts {
    pub fn new(command: Option<Vec<String>>) -> Self {
        Self {
            command: CliLookup::Fixed(command),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            init_cache: Mutex::default(),
            scanned: Mutex::default(),
        }
    }

    fn command(&self) -> Option<Vec<String>> {
        match &self.command {
            CliLookup::Live(cli) => cli.as_ref().and_then(Cli::command),
            CliLookup::Fixed(command) => command.clone(),
        }
    }

    /// `CODEBUDDY_CONFIG_DIR` for an account, except for the default directory.
    fn env_for(&self, account: &Account) -> Vec<(String, String)> {
        if self
            .default_home()
            .is_some_and(|home| crate::same_path(&home, &account.home))
        {
            return Vec::new();
        }
        vec![(
            "CODEBUDDY_CONFIG_DIR".to_owned(),
            account.home.display().to_string(),
        )]
    }

    async fn probe_init(&self, account: &Account, command: &[String]) -> Result<InitCache, CoreError> {
        let env = crate::proxy_env_with_base(self.env_for(account), account.proxy.as_deref(), account.egress);
        let init = codebuddy_native::probe(command, &env).await?;
        let mut models = models_of(&init);
        let login = init.get("account").filter(|a| a.is_object());
        if let Some(uid) = login.and_then(|a| a.get("uid")).and_then(Value::as_str) {
            let home = account.home.clone();
            let uid = uid.to_owned();
            let (rates, efforts) = tokio::task::spawn_blocking(move || {
                (
                    multipliers(&home, &uid),
                    codebuddy_native::cached_model_efforts(&home, Some(&uid)),
                )
            })
            .await
            .unwrap_or_default();
            for model in &mut models {
                model.credit_multiplier = rates.get(&model.id).copied();
                model.efforts = efforts.get(&model.id).cloned();
            }
        }
        let entry = InitCache { init, models };
        if entry
            .init
            .get("account")
            .is_some_and(|a| a.is_object())
        {
            crate::lock_unpoisoned(&self.init_cache).insert(account.home.clone(), entry.clone());
        } else {
            crate::lock_unpoisoned(&self.init_cache).remove(&account.home);
        }
        Ok(entry)
    }

    async fn read_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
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
        let Some(command) = self.command() else {
            status.note = Some(
                "the CodeBuddy CLI is not installed (npm install -g @tencent-ai/codebuddy-code)"
                    .into(),
            );
            status.login_unknown = true;
            return (status, Vec::new());
        };
        let cached = crate::lock_unpoisoned(&self.init_cache)
            .get(&account.home)
            .cloned();
        let mut from_cache = cached.is_some();
        let mut entry = match cached {
            Some(entry) => entry,
            None => match self.probe_init(account, &command).await {
                Ok(entry) => entry,
                Err(err) => {
                    status.note = Some(format!("cannot ask codebuddy: {err}"));
                    status.login_unknown = true;
                    return (status, Vec::new());
                }
            },
        };
        let shares_login = !self.env_for(account).is_empty();
        let mut enterprise_name = read_initialize(&mut status, &entry.init, shares_login);
        {
            let creds = entry
                .init
                .get("account")
                .filter(|a| a.is_object())
                .and_then(|a| {
                    Some((
                        a.get("token")?.as_str()?.to_owned(),
                        a.get("uid")?.as_str()?.to_owned(),
                    ))
                });
            if let Some((token, uid)) = creds {
                match billing_summary(&token, &uid, account.proxy.as_deref(), account.egress).await
                {
                    Ok(summary) => {
                        read_summary(&mut status, &summary);
                        apply_enterprise_quota_note(&mut status, enterprise_name.as_deref());
                    }
                    Err(_) if from_cache => {
                        // Token may have rotated or signed out; re-probe the CLI once.
                        from_cache = false;
                        crate::lock_unpoisoned(&self.init_cache).remove(&account.home);
                        match self.probe_init(account, &command).await {
                            Ok(fresh) => {
                                entry = fresh;
                                enterprise_name =
                                    read_initialize(&mut status, &entry.init, shares_login);
                                if let Some((token, uid)) = entry
                                    .init
                                    .get("account")
                                    .filter(|a| a.is_object())
                                    .and_then(|a| {
                                        Some((
                                            a.get("token")?.as_str()?,
                                            a.get("uid")?.as_str()?,
                                        ))
                                    })
                                {
                                    match billing_summary(
                                        token,
                                        uid,
                                        account.proxy.as_deref(),
                                        account.egress,
                                    )
                                    .await
                                    {
                                        Ok(summary) => {
                                            read_summary(&mut status, &summary);
                                            apply_enterprise_quota_note(
                                                &mut status,
                                                enterprise_name.as_deref(),
                                            );
                                        }
                                        Err(err) => {
                                            status.note =
                                                Some(format!("cannot read credits: {err}"));
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                status.logged_in = false;
                                status.auth_mode = None;
                                status.source = None;
                                status.as_of = None;
                                status.note = Some(format!("cannot ask codebuddy: {err}"));
                                status.login_unknown = true;
                                return (status, Vec::new());
                            }
                        }
                    }
                    Err(err) => status.note = Some(format!("cannot read credits: {err}")),
                }
            }
        }
        let _ = from_cache;
        (status, entry.models)
    }
}

/// The login's billing summary (`data` of the answer). The token goes into this request's
/// header and nowhere else; errors name the origin, never the token.
async fn billing_summary(
    token: &str,
    uid: &str,
    proxy: Option<&str>,
    egress: Option<EgressPolicy>,
) -> Result<Value, String> {
    let http = crate::http_client_for_egress_async(
        proxy,
        egress.unwrap_or(EgressPolicy::AllowDirect),
        BILLING_TIMEOUT,
        // Without one the API answers "请求不合法" (code 10085).
        Some(concat!("CrossAgents/", env!("CARGO_PKG_VERSION"))),
    )
    .await?;
    let mut failures = Vec::new();
    for origin in BILLING_ORIGINS {
        let answer = http
            .post(format!("{origin}{BILLING_PATH}"))
            .bearer_auth(token)
            .header("X-User-Id", uid)
            .header("Accept-Language", "zh")
            .json(&serde_json::json!({}))
            .send()
            .await;
        let body = match answer {
            Ok(response) => response
                .json::<Value>()
                .await
                .map_err(|e| e.without_url().to_string()),
            Err(e) => Err(e.without_url().to_string()),
        };
        match body {
            Ok(body) if body.get("code").and_then(Value::as_i64) == Some(0) => {
                if let Some(data) = body.get("data").filter(|d| d.is_object()) {
                    return Ok(data.clone());
                }
                failures.push(format!("{origin}: no data"));
            }
            Ok(body) => failures.push(format!(
                "{origin}: code {} {}",
                body.get("code").map(Value::to_string).unwrap_or_default(),
                body.get("msg").and_then(Value::as_str).unwrap_or_default()
            )),
            Err(e) => failures.push(format!("{origin}: {e}")),
        }
    }
    Err(failures.join("; "))
}

// billing summary, multiplier, initialize, and transcript parsing live in `parse.rs` and `transcripts.rs`

#[async_trait]
impl AccountProvider for CodebuddyAccounts {
    fn name(&self) -> &str {
        "codebuddy"
    }

    fn multi_account(&self) -> bool {
        false
    }

    /// `~/.codebuddy`. Not `CODEBUDDY_CONFIG_DIR`: a hub started from a WorkBuddy terminal
    /// inherits WorkBuddy's own, which agents never get.
    fn default_home(&self) -> Option<PathBuf> {
        codebuddy_native::default_home()
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some((status, _)) = self.live.get(account) {
            return status;
        }
        let (status, models) = self.read_status(account).await;
        self.live.insert(account, (status.clone(), models));
        status
    }

    async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        let files = transcript_files(&account.home);
        let mut result = Vec::with_capacity(files.len());
        let mut to_scan = Vec::new();
        {
            let cache = crate::lock_unpoisoned(&self.scanned);
            for path in files {
                let Ok(meta) = path.metadata() else { continue };
                let key = (
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                );
                match cache.get(&path) {
                    Some((m, l, usage)) if (*m, *l) == key => result.extend(usage.clone()),
                    _ => to_scan.push((path, key)),
                }
            }
        }
        let scanned = tokio::task::spawn_blocking(move || {
            to_scan
                .into_iter()
                .map(|(path, key)| {
                    let usage = scan_transcript(&path);
                    (path, key, usage)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| CoreError::Storage(format!("cannot scan CodeBuddy transcripts: {e}")))?;
        let mut cache = crate::lock_unpoisoned(&self.scanned);
        for (path, (modified, len), usage) in scanned {
            result.extend(usage.clone());
            cache.insert(path, (modified, len, usage));
        }
        result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        Ok(result)
    }

    /// The models the CLI listed when the status was last read.
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        if !self.live.contains(account) {
            self.status(account).await;
        }
        self.live
            .get_any(account)
            .map(|(_, models)| models)
            .unwrap_or_default()
    }

    /// The CLI's web UI, served on a free local port: the CLI itself logs in only inside
    /// its TUI, whose menu and login link do not survive being driven through a pipe. The
    /// hub stops the server once the account reports the login.
    fn login_command(&self, account: &Account) -> LoginCommand {
        let port = free_port().unwrap_or(8322);
        let mut command = self.command().unwrap_or_else(|| vec!["codebuddy".into()]);
        command.extend(codebuddy_native::serve_args(port));
        let mut combined: Vec<_> = system_proxy_env()
            .into_iter()
            .chain(self.env_for(account))
            .collect();
        combined = crate::proxy_env_with_base(combined, account.proxy.as_deref(), account.egress);
        let mut env_remove = codebuddy_native::prepare_env(&mut combined);
        let (env, proxy_remove) = crate::split_login_env(combined);
        env_remove.extend(proxy_remove);
        env_remove.sort();
        env_remove.dedup();
        LoginCommand {
            command,
            env,
            env_remove,
            serves: Some(format!("http://localhost:{port}/")),
            opens_browser: false,
        }
    }

    fn forget_status(&self, account: &Account) {
        self.live.invalidate_home(&account.home);
        crate::lock_unpoisoned(&self.init_cache).remove(&account.home);
    }

    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        self.env_for(account)
    }
}

/// A port of this machine nobody listens on right now.
fn free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

#[cfg(test)]
mod tests;
