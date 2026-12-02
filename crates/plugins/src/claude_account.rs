//! Claude Code accounts: one config directory per account (`CLAUDE_CONFIG_DIR`, always one of
//! CrossAgents' own under `<data>/accounts/`; the person's `~/.claude` is never used). Login
//! state comes from `claude auth status`; plan, quota and models from Claude Code itself
//! (`initialize` and `get_usage` over its stream-json protocol, see
//!); token use from its transcripts under `projects/`.
//!
//! A relay account (`Account::api`) has no login to read: Claude Code is pointed at the relay
//! with `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`, "logged in" means the key is set, and
//! there is no plan or quota.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, DataSource, LoginCommand, ModelInfo,
    RequestUsage, SessionUsage, TokenTotals, mask_email,
};
use crossagents_drivers::claude_native::{self, wire};
use serde_json::Value;

/// Live figures are asked of Claude Code at most this often per account: its usage
/// endpoint answers 429 when asked often, and the Claude app asks it too.
const LIVE_TTL: Duration = Duration::from_secs(300);
/// How soon to ask again after a read that brought no quota.
const RETRY_TTL: Duration = Duration::from_secs(60);

type ScanEntry = (SystemTime, u64, Option<SessionUsage>);
/// Cached status read alongside the discovered models.
type LiveEntry = (AccountStatus, Vec<ModelInfo>);

pub struct ClaudeAccounts {
    /// The Claude Code program name or path, resolved on demand where the description says
    /// to look for it.
    program: String,
    live: crate::status_cache::ProxyAwareTtlCache<LiveEntry>,
    api_models: crate::status_cache::ProxyAwareTtlCache<Vec<ModelInfo>>,
    scanned: Mutex<HashMap<PathBuf, ScanEntry>>,
}

impl Default for ClaudeAccounts {
    fn default() -> Self {
        Self::new("claude")
    }
}

impl ClaudeAccounts {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            api_models: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            scanned: Mutex::default(),
        }
    }

    fn program(&self) -> PathBuf {
        crate::builtin::locator("claude")
            .map(|locator| locator.locate_program(&self.program))
            .unwrap_or_else(|| PathBuf::from(&self.program))
    }

    /// What an agent on `account` runs with: its own `CLAUDE_CONFIG_DIR`, and for a relay
    /// account `ANTHROPIC_BASE_URL` and the stored key as `ANTHROPIC_AUTH_TOKEN`. Nothing
    /// else of Claude Code's routing: the person's own variables are removed at launch.
    fn env_for(&self, account: &Account) -> Vec<(String, String)> {
        let mut env = vec![(
            "CLAUDE_CONFIG_DIR".to_owned(),
            account.home.display().to_string(),
        )];
        if let Some(api) = &account.api {
            env.push(("ANTHROPIC_BASE_URL".to_owned(), api.base_url.trim().to_owned()));
            if let Some(key) = crossagents_core::read_api_key(&account.home) {
                env.push(("ANTHROPIC_AUTH_TOKEN".to_owned(), key));
            }
        }
        env
    }

    /// The live login status, then what `auth status` leaves out: the login's email (from
    /// the account's own `.claude.json`).
    async fn read_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
        let (mut status, models) = self.read_live_status(account).await;
        if status.logged_in && status.email.is_none() {
            status.email =
                oauth_email(&account.home.join(".claude.json")).map(|email| mask_email(&email));
        }
        (status, models)
    }

    async fn read_live_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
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
        let env = crate::proxy_env_with_base(self.env_for(account), account.proxy.as_deref(), account.egress);
        let program = self.program();
        let Some(auth) = claude_native::auth_status(&program, &env).await else {
            status.note = Some("cannot run claude (install Claude Code or the Claude app)".into());
            status.login_unknown = true;
            return (status, Vec::new());
        };
        let text = |key: &str| auth.get(key).and_then(Value::as_str);
        status.logged_in = auth.get("loggedIn").and_then(Value::as_bool) == Some(true);
        // An answer without the field says nothing about the login.
        status.login_unknown = auth.get("loggedIn").and_then(Value::as_bool).is_none();
        status.auth_mode = text("authMethod")
            .filter(|m| *m != "none")
            .map(str::to_owned);
        status.email = text("email").map(mask_email);
        status.plan = text("subscriptionType").map(str::to_owned);
        if !status.logged_in {
            status.note = Some("not logged in".into());
            return (status, Vec::new());
        }
        match claude_native::probe_account(&program, &env).await {
            Ok((init, usage)) => {
                if let Some(limits) = wire::usage_limits(&usage) {
                    status.rate_limits = limits.windows;
                    status.limit_reached = limits.reached.is_some();
                    status.credits = limits.credits;
                    status.limits = limits.by_limit;
                    status.plan = limits.plan.or(status.plan);
                } else if usage.get("rate_limits_available").and_then(Value::as_bool) == Some(true)
                {
                    status.note =
                        Some("Claude's usage service did not answer (often rate-limited)".into());
                } else {
                    status.note = Some("no plan limits (API key or another provider)".into());
                }
                status.source = Some(DataSource::Live);
                status.as_of = Some(Utc::now());
                (status, models_of(&init))
            }
            Err(err) => {
                status.note = Some(format!("cannot read the quota: {err}"));
                (status, Vec::new())
            }
        }
    }
}

/// The largest account file read for the login's email; a bigger one is cut short.
const CONFIG_READ_LIMIT: u64 = 16 * 1024 * 1024;

/// Reads a JSON file of at most `CONFIG_READ_LIMIT` bytes; anything else is `None`.
fn read_json_capped(path: &Path) -> Option<Value> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(CONFIG_READ_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    serde_json::from_str(&text).ok()
}

/// The login's email, when `.claude.json` has one.
fn oauth_email(file: &Path) -> Option<String> {
    read_json_capped(file)?
        .pointer("/oauthAccount/emailAddress")?
        .as_str()
        .map(str::trim)
        .filter(|email| email.contains('@'))
        .map(str::to_owned)
}

/// The models Claude Code offers (`initialize`), its default first.
fn models_of(init: &Value) -> Vec<ModelInfo> {
    init.get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("value")?.as_str()?.to_owned();
            Some(ModelInfo {
                name: m
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                description: m
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: model_efforts_of(m),
                id,
            })
        })
        .collect()
}

/// Per-model effort levels from Claude Code's `initialize` model entry (`supportsEffort` /
/// `supportedEffortLevels`). `None` when absent so the plugin's default list applies.
fn model_efforts_of(model: &Value) -> Option<Vec<String>> {
    if model.get("supportsEffort").and_then(Value::as_bool) == Some(false) {
        return Some(Vec::new());
    }
    let arr = model.get("supportedEffortLevels")?.as_array()?;
    let mut levels = Vec::new();
    for item in arr {
        if let Some(effort) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let effort = effort.to_ascii_lowercase();
            if !levels.contains(&effort) {
                levels.push(effort);
            }
        }
    }
    Some(levels)
}

fn has_quota(status: &AccountStatus) -> bool {
    !status.rate_limits.is_empty() || !status.limits.is_empty()
}

/// Transcripts: `projects/<directory>/<session id>.jsonl`.
fn transcript_files(home: &Path) -> Vec<PathBuf> {
    let Ok(projects) = std::fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    projects
        .flatten()
        .filter_map(|dir| std::fs::read_dir(dir.path()).ok())
        .flat_map(|files| files.flatten().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect()
}

/// One reply as the scan gathers it: the line's time, the model it used, and its usage (the
/// last line of a reply carries the whole reply's usage).
type Reply = (Option<DateTime<Utc>>, Option<String>, Value);

/// Token use of one transcript. Claude Code writes each content block of a reply as its
/// own line with the reply's usage so far; the last line of each reply counts.
fn scan_transcript(path: &Path) -> Option<SessionUsage> {
    let file = std::fs::File::open(path).ok()?;
    let mut started_at: Option<DateTime<Utc>> = None;
    let mut model = None;
    let mut originator = None;
    let mut replies: HashMap<String, Reply> = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let at = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|t| t.parse().ok());
        if started_at.is_none() {
            started_at = at;
        }
        if originator.is_none() {
            originator = entry
                .get("entrypoint")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if entry.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let message = entry.get("message").unwrap_or(&Value::Null);
        let asked = message
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.starts_with('<'))
            .map(str::to_owned);
        if model.is_none() {
            model = asked.clone();
        }
        if let (Some(id), Some(usage)) = (
            message.get("id").and_then(Value::as_str),
            message.get("usage"),
        ) {
            replies.insert(id.to_owned(), (at, asked, usage.clone()));
        }
    }
    if replies.is_empty() {
        return None;
    }
    let mut totals = TokenTotals {
        sessions: 1,
        ..TokenTotals::default()
    };
    let mut requests = Vec::with_capacity(replies.len());
    for (at, asked, usage) in replies.into_values() {
        let mut call = TokenTotals::default();
        let num = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        call.input_tokens += num("input_tokens")
            + num("cache_read_input_tokens")
            + num("cache_creation_input_tokens");
        call.cached_input_tokens += num("cache_read_input_tokens");
        call.output_tokens += num("output_tokens");
        call.reasoning_output_tokens += usage
            .pointer("/output_tokens_details/thinking_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        totals.input_tokens += call.input_tokens;
        totals.cached_input_tokens += call.cached_input_tokens;
        totals.output_tokens += call.output_tokens;
        totals.reasoning_output_tokens += call.reasoning_output_tokens;
        // A line without a time of its own belongs to the session's start.
        let at = at.or(started_at).unwrap_or_default();
        requests.push(RequestUsage {
            at,
            model: asked.clone().or_else(|| model.clone()),
            totals: call,
        });
    }
    requests.sort_by_key(|r| r.at);
    let session_id = path.file_stem()?.to_string_lossy().into_owned();
    Some(SessionUsage {
        session_id,
        started_at: started_at.unwrap_or_default(),
        model,
        originator,
        totals,
        requests,
    })
}

#[async_trait]
impl AccountProvider for ClaudeAccounts {
    fn name(&self) -> &str {
        "claude"
    }

    fn default_home(&self) -> Option<PathBuf> {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home).join(".claude"))
    }

    fn user_homes(&self) -> Vec<PathBuf> {
        let mut homes: Vec<PathBuf> = self.default_home().into_iter().collect();
        if let Some(home) = std::env::var_os("CLAUDE_CONFIG_DIR") {
            homes.push(PathBuf::from(home));
        }
        homes
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some(status) = crate::api_status(account) {
            return status;
        }
        if let Some((status, _)) = self.live.get_if(account, |(status, _)| {
            if has_quota(status) { LIVE_TTL } else { RETRY_TTL }
        }) {
            return status;
        }
        let (mut status, mut models) = self.read_status(account).await;
        // A refused read keeps the last quota seen, with its time, rather than blanking it.
        if status.logged_in
            && !has_quota(&status)
            && let Some((last, last_models)) = self.live.get_any(account)
            && has_quota(&last)
        {
            let note = status.note.take();
            status = AccountStatus {
                note: note.map(|n| format!("{n}; showing the last reading")),
                ..last
            };
            if models.is_empty() {
                models = last_models;
            }
        }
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
        .map_err(|e| CoreError::Storage(format!("cannot scan Claude transcripts: {e}")))?;
        let mut cache = crate::lock_unpoisoned(&self.scanned);
        for (path, (modified, len), usage) in scanned {
            result.extend(usage.clone());
            cache.insert(path, (modified, len, usage));
        }
        result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        Ok(result)
    }

    /// The models Claude Code listed when the status was last read (or discovered for a relay).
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
        if !self.live.contains(account) {
            self.status(account).await;
        }
        self.live
            .get_any(account)
            .map(|(_, models)| models)
            .unwrap_or_default()
    }

    fn manual_login(&self, account: &Account) -> Option<Vec<String>> {
        account
            .api
            .as_ref()
            .map(|_| vec!["中转账号没有登录步骤：在账号设置里填写或更换密钥".to_owned()])
    }

    fn login_command(&self, account: &Account) -> LoginCommand {
        let (env, env_remove) =
            crate::login_env_with_proxy(self.env_for(account), account.proxy.as_deref());
        LoginCommand {
            command: vec![
                self.program().display().to_string(),
                "auth".into(),
                "login".into(),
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

    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        self.env_for(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_reply_once_from_transcripts() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("projects").join("C--w");
        std::fs::create_dir_all(&dir).unwrap();
        let line = |id: &str, out: u64| {
            serde_json::json!({ "type": "assistant", "timestamp": "2026-10-22T04:32:11.128Z", "entrypoint": "crossagents",
                "message": { "id": id, "model": "claude-haiku-5-5", "usage": {
                    "input_tokens": 2, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10, "output_tokens": out,
                    "output_tokens_details": { "thinking_tokens": 1 } } } })
            .to_string()
        };
        let text = [
            r#"{"type":"user","timestamp":"2026-10-22T04:32:10.000Z","entrypoint":"crossagents"}"#
                .to_owned(),
            line("m1", 5),
            line("m1", 20),
            line("m2", 7),
        ]
        .join("\n");
        std::fs::write(dir.join("s1.jsonl"), text).unwrap();
        std::fs::write(dir.join("empty.jsonl"), "{\"type\":\"user\"}\n").unwrap();

        let files = transcript_files(home.path());
        assert_eq!(files.len(), 2);
        let usage = scan_transcript(&dir.join("s1.jsonl")).unwrap();
        assert_eq!(usage.session_id, "s1");
        assert_eq!(usage.originator.as_deref(), Some("crossagents"));
        assert_eq!(usage.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(usage.totals.input_tokens, 224);
        assert_eq!(usage.totals.cached_input_tokens, 200);
        assert_eq!(usage.totals.output_tokens, 27);
        // Each reply is one timed request; the last line of a reply carries its usage.
        assert_eq!(usage.requests.len(), 2);
        assert!(
            usage
                .requests
                .iter()
                .all(|r| r.at.to_rfc3339() == "2026-10-22T04:32:11.128+00:00")
        );
        assert_eq!(usage.requests[0].model.as_deref(), Some("claude-haiku-5-5"));
        let outputs: u64 = usage.requests.iter().map(|r| r.totals.output_tokens).sum();
        assert_eq!(outputs, 27);
        assert!(scan_transcript(&dir.join("empty.jsonl")).is_none());
    }

    #[test]
    fn models_come_from_initialize() {
        let init = serde_json::json!({ "models": [
            { "value": "default", "displayName": "Default (recommended)", "description": "Opus 5.5",
              "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "max"] },
            { "value": "haiku", "displayName": "Haiku 5.5", "supportsEffort": false },
            { "value": "legacy", "displayName": "Legacy" } ] });
        let models = models_of(&init);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["default", "haiku", "legacy"]
        );
        assert_eq!(models[1].name, "Haiku 5.5");
        assert_eq!(
            models[0].efforts,
            Some(vec![
                "low".into(),
                "medium".into(),
                "high".into(),
                "max".into()
            ])
        );
        assert_eq!(models[1].efforts, Some(Vec::new()));
        assert_eq!(models[2].efforts, None);
    }

    fn account(home: PathBuf) -> Account {
        Account {
            api: None,
            egress: None,
            proxy: None,
            id: "claude".into(),
            provider: "claude".into(),
            label: String::new(),
            home,
            created_at: Utc::now(),
        }
    }

    fn relay(home: PathBuf) -> Account {
        Account {
            api: Some(crossagents_core::AccountApi {
                base_url: "https://relay.example.com/anthropic".into(),
                key_hint: Some("cdef".into()),
                models: vec!["relay-model".into()],
            }),
            id: "claude-relay".into(),
            ..account(home)
        }
    }

    #[test]
    fn every_account_runs_in_its_own_config_dir() {
        let accounts = ClaudeAccounts::default();
        // Even the directory Claude Code would use by default is named explicitly: nothing is
        // left to the CLI's own idea of where its login is.
        let home = tempfile::tempdir().unwrap();
        let acct = account(home.path().to_path_buf());
        assert_eq!(
            accounts.agent_env(&acct),
            [(
                "CLAUDE_CONFIG_DIR".to_owned(),
                home.path().display().to_string()
            )]
        );
    }

    #[tokio::test]
    async fn a_relay_account_gets_its_endpoint_and_key_in_the_environment_only() {
        let home = tempfile::tempdir().unwrap();
        let key = "sk-relay-test-0123456789abcdef";
        crossagents_core::write_api_key(home.path(), key).unwrap();
        let accounts = ClaudeAccounts::default();
        let acct = relay(home.path().to_path_buf());

        let env = accounts.agent_env(&acct);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("CLAUDE_CONFIG_DIR"), Some(home.path().display().to_string().as_str()));
        assert_eq!(get("ANTHROPIC_BASE_URL"), Some("https://relay.example.com/anthropic"));
        assert_eq!(get("ANTHROPIC_AUTH_TOKEN"), Some(key));

        // The key is in no argument of any command this provider hands out, and not in the
        // account the API returns.
        let login = accounts.login_command(&acct);
        assert!(!login.command.iter().any(|a| a.contains(key)));
        assert!(!serde_json::to_string(&acct).unwrap().contains(key));
        assert!(!serde_json::to_string(&acct).unwrap().contains("0123456789"));

        // Logged in means the key is set; no plan, no quota, and it says so.
        let status = accounts.status(&acct).await;
        assert!(status.logged_in);
        assert_eq!(status.auth_mode.as_deref(), Some("api_key"));
        assert!(status.plan.is_none() && status.rate_limits.is_empty() && status.limits.is_empty());
        let note = status.note.clone().unwrap();
        assert!(note.contains("relay.example.com") && note.contains("没有套餐和额度"), "{note}");
        assert!(!serde_json::to_string(&status).unwrap().contains(key));
        assert!(accounts.manual_login(&acct).is_some());

        // The models are the ones the person listed.
        let models = accounts.models(&acct).await;
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["relay-model"]);

        // Without a key it is not logged in, and no token is in the environment.
        crossagents_core::remove_api_key(home.path());
        assert!(!accounts.status(&acct).await.logged_in);
        assert!(!accounts.agent_env(&acct).iter().any(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN"));
    }

    #[test]
    fn the_login_email_comes_from_the_accounts_own_file() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"ada@example.com","displayName":"Ada"}}"#,
        )
        .unwrap();
        assert_eq!(
            oauth_email(&home.path().join(".claude.json")).as_deref(),
            Some("ada@example.com")
        );
        assert_eq!(mask_email("ada@example.com"), "a***@example.com");
        std::fs::write(home.path().join(".claude.json"), "{}").unwrap();
        assert_eq!(oauth_email(&home.path().join(".claude.json")), None);
        assert_eq!(oauth_email(&home.path().join("missing.json")), None);
    }

    #[tokio::test]
    async fn relay_account_with_empty_models_auto_discovers_via_v1_models() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"data":[{"id":"claude-opus-4-5"},{"id":"gpt-5.2"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let home = tempfile::tempdir().unwrap();
        crossagents_core::write_api_key(home.path(), "sk-test-relay").unwrap();
        let acct = Account {
            api: Some(crossagents_core::AccountApi {
                base_url: format!("http://{addr}"),
                key_hint: Some("elay".into()),
                models: vec![],
            }),
            ..account(home.path().to_path_buf())
        };
        let accounts = ClaudeAccounts::default();
        let models = accounts.models(&acct).await;
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["claude-opus-4-5", "gpt-5.2"]
        );
        // Served from cache on second call without hitting the listener again.
        let cached = accounts.models(&acct).await;
        assert_eq!(cached.len(), 2);
    }
}
