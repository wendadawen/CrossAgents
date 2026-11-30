//! Claude Code accounts: one config directory per login (`CLAUDE_CONFIG_DIR`; the default is
//! `~/.claude`). Login state comes from `claude auth status`; plan, quota and models from
//! Claude Code itself (`initialize` and `get_usage` over its stream-json protocol, see
//! docs/research/claude-stream-json.md); token use from its transcripts under `projects/`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::net::IpAddr;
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
            scanned: Mutex::default(),
        }
    }

    fn program(&self) -> PathBuf {
        crate::builtin::locator("claude")
            .map(|locator| locator.locate_program(&self.program))
            .unwrap_or_else(|| PathBuf::from(&self.program))
    }

    /// `CLAUDE_CONFIG_DIR` for an account, except for the default directory: Claude Code
    /// keeps that login's `.claude.json` beside it, not inside, so it must stay unset.
    fn env_for(&self, account: &Account) -> Vec<(String, String)> {
        if self
            .default_home()
            .is_some_and(|home| crate::same_path(&home, &account.home))
        {
            return Vec::new();
        }
        vec![(
            "CLAUDE_CONFIG_DIR".to_owned(),
            account.home.display().to_string(),
        )]
    }

    /// The live login status, then what `auth status` leaves out: the login's email (from
    /// `.claude.json`) and whether model requests go to an API override instead.
    async fn read_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
        let (mut status, models) = self.read_live_status(account).await;
        if status.logged_in && status.email.is_none() {
            let file = account_file(&account.home, user_home_without_config_dir().as_deref());
            status.email = oauth_email(&file).map(|email| mask_email(&email));
        }
        let settings = read_json_capped(&account.home.join("settings.json"));
        if let Some(api) = api_override(settings.as_ref(), |key| std::env::var(key).ok()) {
            apply_api_override(&mut status, &api);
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
        let env = crate::proxy_env_with_base(
            self.env_for(account),
            account.proxy.as_deref(),
            account.egress,
        );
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

/// The largest settings or account file read for these hints; a bigger one is cut short.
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

/// The user's home, unless `CLAUDE_CONFIG_DIR` moves Claude Code's files elsewhere.
fn user_home_without_config_dir() -> Option<PathBuf> {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        return None;
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Where Claude Code keeps the login's `.claude.json` (`oauthAccount`): beside the default
/// directory `~/.claude` (`~/.claude.json`), inside any other config directory.
fn account_file(home: &Path, user_home: Option<&Path>) -> PathBuf {
    match user_home {
        Some(user) if crate::same_path(&user.join(".claude"), home) => user.join(".claude.json"),
        _ => home.join(".claude.json"),
    }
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

/// Where Claude Code's model requests go instead of the subscription login.
#[derive(Debug, PartialEq)]
enum ApiOverride {
    /// `ANTHROPIC_BASE_URL` is set; only its `scheme://host:port` is ever shown.
    Endpoint {
        origin: String,
        loopback: bool,
        from_settings: bool,
    },
    /// An API key or token (or `apiKeyHelper`) is set without a base URL. Values never leave.
    Credentials,
}

/// The API override in effect: `settings.json`'s `env` wins over the hub's own environment
/// (`process`), and `apiKeyHelper` counts as a credential.
fn api_override(
    settings: Option<&Value>,
    process: impl Fn(&str) -> Option<String>,
) -> Option<ApiOverride> {
    let settings_env = settings
        .and_then(|s| s.get("env"))
        .and_then(Value::as_object);
    let nonempty = |v: &str| {
        let v = v.trim();
        (!v.is_empty()).then(|| v.to_owned())
    };
    let lookup = |key: &str| -> Option<(String, bool)> {
        settings_env
            .and_then(|env| env.get(key))
            .and_then(Value::as_str)
            .and_then(nonempty)
            .map(|v| (v, true))
            .or_else(|| {
                process(key)
                    .and_then(|v| nonempty(v.as_str()))
                    .map(|v| (v, false))
            })
    };
    let base = lookup("ANTHROPIC_BASE_URL");
    let has_credential = ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]
        .iter()
        .any(|key| lookup(*key).is_some())
        || settings
            .and_then(|s| s.get("apiKeyHelper"))
            .and_then(Value::as_str)
            .and_then(nonempty)
            .is_some();
    match base {
        Some((raw, from_settings)) => {
            let (origin, loopback) = match origin_of(&raw) {
                Some((origin, host)) => (origin, is_loopback(&host)),
                None => ("（地址格式无法识别，未显示）".to_owned(), false),
            };
            Some(ApiOverride::Endpoint {
                origin,
                loopback,
                from_settings,
            })
        }
        None => has_credential.then_some(ApiOverride::Credentials),
    }
}

/// `scheme://host[:port]` of an http(s) URL, and its lowercased host. Credentials, path,
/// query and fragment are dropped.
fn origin_of(raw: &str) -> Option<(String, String)> {
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_port)| host_port);
    let (host, port) = match host_port.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match host_port.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        },
    };
    if host.is_empty() {
        return None;
    }
    let port = port.filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let shown_host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let origin = match port {
        Some(port) => format!("{scheme}://{shown_host}:{port}"),
        None => format!("{scheme}://{shown_host}"),
    };
    Some((origin, host.to_ascii_lowercase()))
}

fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The note the account card shows for an API override. It names the endpoint's origin and
/// the source, never a credential's value.
fn api_override_note(api: &ApiOverride) -> String {
    match api {
        ApiOverride::Endpoint {
            origin,
            loopback,
            from_settings,
        } => {
            let source = if *from_settings {
                "settings.json 里的"
            } else {
                "CrossAgents 进程环境里的"
            };
            let mut note = format!(
                "模型请求发往{source} ANTHROPIC_BASE_URL（{origin}），不走订阅登录。"
            );
            if *loopback {
                note.push_str(
                    "这是本机中转（如 cc switch），CrossAgents 给账号配的代理不覆盖它的上游出口，上游走哪条网络由中转程序决定。",
                );
            }
            note
        }
        ApiOverride::Credentials => {
            "模型请求使用 API 凭据（settings.json 或进程环境里的 ANTHROPIC_AUTH_TOKEN / ANTHROPIC_API_KEY / apiKeyHelper，值不显示），不走订阅登录。"
                .to_owned()
        }
    }
}

fn apply_api_override(status: &mut AccountStatus, api: &ApiOverride) {
    status.auth_mode = Some("api_override".into());
    let note = api_override_note(api);
    status.note = Some(match status.note.take() {
        Some(previous) => format!("{note}\n{previous}"),
        None => note,
    });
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
        if let Some(home) = std::env::var_os("CLAUDE_CONFIG_DIR") {
            return Some(PathBuf::from(home));
        }
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home).join(".claude"))
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some((status, _)) = self.live.get_if(account, |(status, _)| {
            if has_quota(status) {
                LIVE_TTL
            } else {
                RETRY_TTL
            }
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
            let cache = self.scanned.lock().unwrap();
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
        let mut cache = self.scanned.lock().unwrap();
        for (path, (modified, len), usage) in scanned {
            result.extend(usage.clone());
            cache.insert(path, (modified, len, usage));
        }
        result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
        Ok(result)
    }

    /// The models Claude Code listed when the status was last read.
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        if !self.live.contains(account) {
            self.status(account).await;
        }
        self.live
            .get_any(account)
            .map(|(_, models)| models)
            .unwrap_or_default()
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
    fn the_default_directory_keeps_claude_config_dir_unset() {
        let accounts = ClaudeAccounts::default();
        let account = |home: PathBuf| Account {
            codebuddy_site: None,
            egress: None,
            proxy: None,
            id: "claude".into(),
            provider: "claude".into(),
            label: String::new(),
            home,
            created_at: Utc::now(),
        };
        if let Some(default) = accounts.default_home() {
            assert!(accounts.agent_env(&account(default)).is_empty());
        }
        let other = account(PathBuf::from("/accounts/claude-work"));
        assert_eq!(
            accounts.agent_env(&other),
            [(
                "CLAUDE_CONFIG_DIR".to_owned(),
                other.home.display().to_string()
            )]
        );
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

    #[test]
    fn the_login_email_comes_from_the_account_file_beside_the_default_directory() {
        let user = tempfile::tempdir().unwrap();
        let default_home = user.path().join(".claude");
        std::fs::create_dir_all(&default_home).unwrap();
        // The default directory's account file sits beside it, in the user's home.
        assert_eq!(
            account_file(&default_home, Some(user.path())),
            user.path().join(".claude.json")
        );
        // A custom CLAUDE_CONFIG_DIR keeps its own file inside.
        let work = user.path().join("accounts").join("work");
        assert_eq!(
            account_file(&work, Some(user.path())),
            work.join(".claude.json")
        );
        std::fs::write(
            user.path().join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"ada@example.com","displayName":"Ada"}}"#,
        )
        .unwrap();
        let file = account_file(&default_home, Some(user.path()));
        assert_eq!(oauth_email(&file).as_deref(), Some("ada@example.com"));
        assert_eq!(mask_email("ada@example.com"), "a***@example.com");

        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join(".claude.json"), "{}").unwrap();
        assert_eq!(oauth_email(&account_file(&work, Some(user.path()))), None);
        assert_eq!(oauth_email(&user.path().join("missing.json")), None);
    }

    #[test]
    fn a_loopback_base_url_is_an_api_override_that_shows_only_its_origin() {
        let settings = serde_json::json!({ "env": {
            "ANTHROPIC_BASE_URL": "http://user:pw-secret@127.0.0.1:15721/v1?key=abc-secret",
            "ANTHROPIC_AUTH_TOKEN": "sk-token-secret" } });
        let api = api_override(Some(&settings), |_| None).unwrap();
        assert_eq!(
            api,
            ApiOverride::Endpoint {
                origin: "http://127.0.0.1:15721".into(),
                loopback: true,
                from_settings: true,
            }
        );
        let mut status = blank_status(true);
        apply_api_override(&mut status, &api);
        assert_eq!(status.auth_mode.as_deref(), Some("api_override"));
        let note = status.note.clone().unwrap();
        assert!(note.contains("http://127.0.0.1:15721"), "{note}");
        assert!(note.contains("不走订阅登录"), "{note}");
        assert!(note.contains("这是本机中转（如 cc switch）"), "{note}");
        assert_no_secret(&status);
    }

    #[test]
    fn a_remote_base_url_is_an_override_without_the_relay_sentence() {
        let settings = serde_json::json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://relay.example.com/anthropic/v1?token=xyz-secret" } });
        let api = api_override(Some(&settings), |_| None).unwrap();
        let note = api_override_note(&api);
        assert!(note.contains("https://relay.example.com"), "{note}");
        assert!(!note.contains("本机中转"), "{note}");
        assert!(
            !note.contains("xyz-secret") && !note.contains("/anthropic"),
            "{note}"
        );
    }

    #[test]
    fn the_hubs_own_environment_counts_and_settings_win() {
        let process = |key: &str| match key {
            "ANTHROPIC_BASE_URL" => Some("http://localhost:8080".to_owned()),
            _ => None,
        };
        let api = api_override(None, process).unwrap();
        assert_eq!(
            api,
            ApiOverride::Endpoint {
                origin: "http://localhost:8080".into(),
                loopback: true,
                from_settings: false,
            }
        );
        let settings =
            serde_json::json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example.com" } });
        let api = api_override(Some(&settings), process).unwrap();
        assert!(
            matches!(api, ApiOverride::Endpoint { ref origin, from_settings: true, .. } if origin == "https://a.example.com")
        );
    }

    #[test]
    fn credentials_without_a_base_url_are_an_override_and_their_values_stay_hidden() {
        let settings = serde_json::json!({ "apiKeyHelper": "/opt/key-helper --secret-arg" });
        assert_eq!(
            api_override(Some(&settings), |_| None),
            Some(ApiOverride::Credentials)
        );
        let settings = serde_json::json!({ "env": { "ANTHROPIC_API_KEY": "sk-key-secret" } });
        let api = api_override(Some(&settings), |_| None).unwrap();
        let mut status = blank_status(true);
        apply_api_override(&mut status, &api);
        assert_eq!(status.auth_mode.as_deref(), Some("api_override"));
        assert!(!status.note.clone().unwrap().contains("本机中转"));
        assert_no_secret(&status);
        assert_eq!(api_override(None, |_| None), None);
        let empty = serde_json::json!({ "env": { "ANTHROPIC_BASE_URL": "  " } });
        assert_eq!(api_override(Some(&empty), |_| None), None);
    }

    #[test]
    fn settings_are_read_from_the_account_directory() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("settings.json"),
            r#"{"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:9000","ANTHROPIC_AUTH_TOKEN":"sk-file-secret"}}"#,
        )
        .unwrap();
        let settings = read_json_capped(&home.path().join("settings.json"));
        let api = api_override(settings.as_ref(), |_| None).unwrap();
        assert!(matches!(
            api,
            ApiOverride::Endpoint {
                loopback: true,
                from_settings: true,
                ..
            }
        ));
        assert!(read_json_capped(&home.path().join("missing.json")).is_none());
    }

    fn blank_status(logged_in: bool) -> AccountStatus {
        AccountStatus {
            logged_in,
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
        }
    }

    /// Nothing secret the settings carried may appear in what the status shows.
    fn assert_no_secret(status: &AccountStatus) {
        let shown = serde_json::to_string(status).unwrap();
        for secret in ["secret", "pw-", "abc-", "sk-"] {
            assert!(!shown.contains(secret), "{secret} leaked: {shown}");
        }
    }
}
