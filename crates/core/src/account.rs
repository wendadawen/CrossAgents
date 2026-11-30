//! Accounts behind agents: login, plan, quota and token usage.
//!
//! An account is one login with a vendor (e.g. a ChatGPT account for Codex), or a relay
//! (`Account::api`: a base URL and a key, for Claude and Codex). CrossAgents owns every
//! account: each one has its own directory under `<data>/accounts/`, and nothing in the
//! user's own CLI directories or shell environment reaches an agent. Agents bind to an
//! account; the account's provider knows how to inspect it. Credentials never leave the
//! provider: nothing here carries a token.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One observed egress for an account. Missing values mean the lookup failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressRecord {
    pub account: String,
    pub egress_ip: Option<String>,
    pub asn: Option<String>,
    pub country: Option<String>,
    pub at: DateTime<Utc>,
}

use crate::error::CoreError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Account {
    /// Set for a relay / API account (Claude and Codex only): requests go to `base_url` with
    /// the account's key instead of a vendor login. The key itself is kept in a file under
    /// `home` (see [`write_api_key`]) and never travels in this struct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub api: Option<AccountApi>,
    /// Whether a session on this account may reach the vendor's API without the proxy.
    /// `None` takes [`EgressPolicy::default_for_provider`]'s answer, so accounts stored
    /// before the policy existed read as their provider's default.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub egress: Option<EgressPolicy>,
    /// Optional proxy override for this account: `"direct"` for a direct connection without
    /// proxy, or a proxy URL (e.g. `"http://127.0.0.1:7890"`). `None` follows the system or
    /// hub environment proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub proxy: Option<String>,
    /// Unique, same rules as agent names (e.g. `codex-main`).
    pub id: String,
    /// The provider that manages it, e.g. `codex`.
    pub provider: String,
    pub label: String,
    /// The provider's home for this account (for Codex: its `CODEX_HOME`): a directory of
    /// CrossAgents' own under `<data>/accounts/`, never the CLI's default one.
    pub home: PathBuf,
    pub created_at: DateTime<Utc>,
}

/// The relay behind an API account. The key is not here: only the last characters of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AccountApi {
    /// Where requests go, e.g. `https://relay.example.com/v1`.
    pub base_url: String,
    /// The last 4 characters of the key, to tell keys apart; `None` while no key is set
    /// (or the key is too short to show a part of).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub key_hint: Option<String>,
    /// The models agents on this account are offered; empty means the plugin's own list.
    #[serde(default)]
    pub models: Vec<String>,
}

impl AccountApi {
    /// The relay's host (no scheme, credentials, port or path): what a person is shown of
    /// where requests go.
    pub fn host(&self) -> Option<String> {
        let raw = self.base_url.trim();
        let rest = raw.split_once("://").map_or(raw, |(_, rest)| rest);
        let authority = rest.split(['/', '?', '#']).next()?;
        let authority = authority.rsplit('@').next()?;
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6.split_once(']').map_or(v6, |(host, _)| host),
            None => authority.split(':').next()?,
        };
        (!host.is_empty()).then(|| host.to_owned())
    }

    /// Whether the relay's host is this machine (a local gateway).
    pub fn is_loopback(&self) -> bool {
        self.host().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    }
}

/// The label of the one account a machine-login vendor (Antigravity, Cursor, CodeBuddy) has.
pub const MACHINE_LOGIN_LABEL: &str = "本机登录";

/// The refusal for a second account of a vendor that only has the machine's own login.
pub fn machine_login_only_message(vendor: &str) -> String {
    format!("{vendor} 只能用本机登录，不支持多账号")
}

/// The file in an account's home that holds a relay key. Only on the hub machine.
pub const API_KEY_FILE: &str = ".crossagents-api-key";

/// The relay key stored for the account whose home is `home`, if there is one.
pub fn read_api_key(home: &Path) -> Option<String> {
    let key = std::fs::read_to_string(home.join(API_KEY_FILE)).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Stores `key` for the account whose home is `home`, readable by this user only (0600 on
/// Unix). The file is written aside and moved into place, so a key is never visible with
/// wider permissions.
pub fn write_api_key(home: &Path, key: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(home)?;
    let target = home.join(API_KEY_FILE);
    let aside = home.join(format!("{API_KEY_FILE}.tmp"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&aside)?;
    file.write_all(key.trim().as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&aside, &target)
}

/// Deletes the relay key stored in `home`. A missing file is fine.
pub fn remove_api_key(home: &Path) {
    let _ = std::fs::remove_file(home.join(API_KEY_FILE));
}

/// What to show of a key: its last 4 characters, or nothing when it is too short for that
/// to be safe.
pub fn api_key_hint(key: &str) -> Option<String> {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    (chars.len() >= 8).then(|| chars[chars.len() - 4..].iter().collect())
}

/// Whether `key` names an inherited environment variable that could route a vendor CLI to
/// another API or carry a credential or config directory of the person's own tools (cc
/// switch, a shell profile, another CLI session): `ANTHROPIC_*`, `CLAUDE_CONFIG_DIR`,
/// `CLAUDE_CODE_USE_BEDROCK` / `USE_VERTEX` / `USE_FOUNDRY` / `OAUTH_TOKEN`, `OPENAI_API_KEY`,
/// `OPENAI_BASE_URL`, `CODEX_HOME`, and Qoder's `QODER_*` / `QODERCLI_*` / `QODERCN_*`
/// config and credential variables. Case-insensitive, as Windows reads names.
pub fn is_inherited_account_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.starts_with("ANTHROPIC_")
        || upper.starts_with("QODER_")
        || upper.starts_with("QODERCLI_")
        || upper.starts_with("QODERCN_")
        || ACCOUNT_ENV_NAMES.contains(&upper.as_str())
}

/// The fixed names among [`is_inherited_account_env_key`]'s: what a command written for a
/// person's own terminal unsets first (it cannot enumerate the terminal's `ANTHROPIC_*`).
pub const ACCOUNT_ENV_NAMES: [&str; 14] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_API_BASE",
    "OPENAI_ORG_ID",
    "OPENAI_ORGANIZATION",
    "CODEX_HOME",
    "CODEX_API_KEY",
    "CROSSAGENTS_RELAY_BASE_URL",
    "CROSSAGENTS_RELAY_KEY",
];

/// Names a command written for the person's own terminal unsets besides
/// [`ACCOUNT_ENV_NAMES`]: the `ANTHROPIC_*` and `QODER_*` ones that are known by name (a prefix
/// cannot be unset).
const TERMINAL_UNSET_EXTRA: [&str; 15] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "QODER_CONFIG_DIR",
    "QODER_PERSONAL_ACCESS_TOKEN",
    "QODER_SERVICE_ACCOUNT_KEY",
    "QODERCN_SERVICE_ACCOUNT_KEY",
    "QODER_SDK_ACCESS_TOKEN",
    "QODER_REGION",
];

/// The variables a command for the person's own terminal unsets before it sets the account's
/// own: the fixed names above plus `inherited` (what the hub's own environment has that
/// [`is_inherited_account_env_key`] names: the terminal usually has the same). Sorted, each
/// once.
pub fn terminal_unset_names(inherited: &[String]) -> Vec<String> {
    let mut names: Vec<String> = ACCOUNT_ENV_NAMES
        .iter()
        .chain(TERMINAL_UNSET_EXTRA.iter())
        .map(|name| (*name).to_owned())
        .chain(inherited.iter().cloned())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The variables of this process's own environment that [`is_inherited_account_env_key`]
/// names: what a CLI started for an account must not inherit. A variable the account's own
/// environment sets again is set after this removal, so the account's value wins.
pub fn inherited_account_env_keys() -> Vec<String> {
    account_env_keys_among(std::env::vars_os().filter_map(|(key, _)| key.into_string().ok()))
}

/// The names among `names` that [`is_inherited_account_env_key`] says a CLI must not inherit.
pub fn account_env_keys_among(names: impl IntoIterator<Item = String>) -> Vec<String> {
    names
        .into_iter()
        .filter(|key| is_inherited_account_env_key(key))
        .collect()
}

/// Environment variables that carry a relay account's endpoint and key to the Codex driver
/// (which turns them into a custom model provider; the key stays in the environment).
pub const RELAY_BASE_URL_ENV: &str = "CROSSAGENTS_RELAY_BASE_URL";
pub const RELAY_KEY_ENV: &str = "CROSSAGENTS_RELAY_KEY";

impl Account {
    /// The egress policy to enforce: what the account says, else its provider's default.
    pub fn egress_policy(&self) -> EgressPolicy {
        self.egress
            .unwrap_or_else(|| EgressPolicy::default_for_provider(&self.provider))
    }
}

/// How far a session on an account may go to reach its vendor's API, in particular
/// whether a dead proxy may fall back to a direct connection.
///
/// A direct connection carries no proxy node: the vendor sees this machine's own address,
/// and the login is the one thing CrossAgents exists to keep out of that position. Overseas
/// vendors default to [`EgressPolicy::ProxyOnly`]; a domestic vendor that is reachable
/// directly anyway keeps the old fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum EgressPolicy {
    /// Never fall back to a direct connection: a proxy that cannot carry the traffic fails
    /// the session instead.
    ProxyOnly,
    /// Fall back to a direct connection when the proxy cannot carry it, as CrossAgents did
    /// before this policy existed.
    AllowDirect,
}

/// The variable the hub sets in an agent's environment to pass its account's
/// [`EgressPolicy`]; drivers take it from there and do not read configuration.
pub const EGRESS_ENV: &str = "CROSSAGENTS_EGRESS_POLICY";

impl EgressPolicy {
    /// The policy an account gets when it does not name one.
    ///
    /// `claude`, `codex` and `antigravity` logins are overseas vendors, where a bare-IP direct connection
    /// is exactly the exposure the policy exists to stop; everything else keeps the old
    /// behaviour. `[accounts] egress_default` / `egress_by_provider` in `config.toml`
    /// override this.
    pub fn default_for_provider(provider: &str) -> Self {
        match provider {
            "claude" | "codex" | "antigravity" => Self::ProxyOnly,
            _ => Self::AllowDirect,
        }
    }

    /// The value written to [`EGRESS_ENV`] and `config.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProxyOnly => "proxy_only",
            Self::AllowDirect => "allow_direct",
        }
    }

    /// The policy named by [`EGRESS_ENV`] in `env` (the session's own environment), if any.
    pub fn from_env(env: &[(String, String)]) -> Option<Self> {
        env.iter()
            .rev()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(EGRESS_ENV).then_some(value))
            .and_then(|value| match value.trim() {
                "proxy_only" => Some(Self::ProxyOnly),
                "allow_direct" => Some(Self::AllowDirect),
                _ => None,
            })
    }
}

/// Where a status figure came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    /// Asked the vendor just now.
    Live,
    /// The last value recorded in local session logs.
    Snapshot,
}

/// One rate-limit window, e.g. "5% of the 30-day allowance used".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RateWindow {
    pub name: String,
    pub used_percent: f64,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub window_seconds: Option<u64>,
    pub resets_at: Option<DateTime<Utc>>,
    /// What is left and what there was, for a pool of credits rather than a time window
    /// (e.g. CodeBuddy's "套餐基础积分": 466 of 500).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub remaining: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub total: Option<f64>,
}

/// One of an account's separate limits, e.g. the general Codex limit and one for a
/// particular model, each with its own windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LimitGroup {
    /// The vendor's id, e.g. `codex`.
    pub id: String,
    /// The vendor's name for it, when it has one.
    pub name: Option<String>,
    /// The model it applies to, when it is model-specific.
    pub model: Option<String>,
    pub windows: Vec<RateWindow>,
    /// The vendor says this limit is used up.
    pub reached: bool,
}

/// A credit that resets the limits once (Codex grants these, e.g. monthly).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ResetCredit {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    /// `available`, or the vendor's word for used / expired.
    pub status: String,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Credits {
    pub has_credits: bool,
    pub unlimited: bool,
    /// As reported by the vendor (a decimal string).
    pub balance: Option<String>,
}

/// Everything known about an account right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AccountStatus {
    pub logged_in: bool,
    /// e.g. `chatgpt` or `api_key`.
    pub auth_mode: Option<String>,
    /// Masked, e.g. `z***@gmail.com`.
    pub email: Option<String>,
    /// e.g. `free`, `plus`, `pro`.
    pub plan: Option<String>,
    pub subscription_until: Option<DateTime<Utc>>,
    pub rate_limits: Vec<RateWindow>,
    pub limit_reached: bool,
    pub credits: Option<Credits>,
    /// Every separate limit with its windows (when the vendor has several, e.g. one per
    /// model); `rate_limits` is the main one.
    #[serde(default)]
    pub limits: Vec<LimitGroup>,
    /// Credits that reset the limits once.
    #[serde(default)]
    pub reset_credits: Vec<ResetCredit>,
    /// Where the quota figures came from, and when.
    pub source: Option<DataSource>,
    pub as_of: Option<DateTime<Utc>>,
    /// Why live data is missing or degraded, if it is.
    pub note: Option<String>,
    /// The read could not tell whether the account is logged in: the CLI could not run, did
    /// not answer in time, or said nothing usable. `logged_in` is then `false` but says
    /// nothing about the login, so it is never taken for a logout, and never for a risk
    /// signal.
    #[serde(default)]
    pub login_unknown: bool,
}

/// Token counts of one group of sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TokenTotals {
    pub sessions: u32,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub input_tokens: u64,
    /// Part of `input_tokens` served from the prompt cache.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cached_input_tokens: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub output_tokens: u64,
    /// Part of `output_tokens` spent on reasoning.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub reasoning_output_tokens: u64,
    /// Credits spent, for vendors that bill in credits (CodeBuddy); 0 elsewhere.
    #[serde(default)]
    pub credits: f64,
}

impl TokenTotals {
    pub fn add(&mut self, other: &TokenTotals) {
        self.sessions += other.sessions;
        self.input_tokens += other.input_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.output_tokens += other.output_tokens;
        self.reasoning_output_tokens += other.reasoning_output_tokens;
        self.credits += other.credits;
    }

    /// Share of input served from cache, 0..=1.
    pub fn cache_hit_rate(&self) -> f64 {
        if self.input_tokens == 0 {
            0.0
        } else {
            self.cached_input_tokens as f64 / self.input_tokens as f64
        }
    }
}

/// Token use of one vendor session, as recorded by the vendor's own logs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUsage {
    /// The vendor's session id (for ACP agents, the ACP session id).
    pub session_id: String,
    pub started_at: DateTime<Utc>,
    pub model: Option<String>,
    /// Who started it, e.g. `crossagents` or the vendor's own CLI.
    pub originator: Option<String>,
    pub totals: TokenTotals,
    /// Each model call of the session, oldest first, when the vendor's logs time them.
    /// Empty when only the session total is known: a session is then counted on the day it
    /// started, while a session with requests is counted per request (see
    /// [`crate::AccountProvider::usage_sessions`]).
    #[serde(default)]
    pub requests: Vec<RequestUsage>,
}

/// One model call (one request to the vendor), timed by the vendor's own log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestUsage {
    /// When the request was made (UTC; a usage series buckets it by local time).
    pub at: DateTime<Utc>,
    /// The model it asked for, when the log says (a session may switch models mid-way).
    pub model: Option<String>,
    /// What it used. `sessions` stays 0: a request is not a session.
    pub totals: TokenTotals,
}

/// A model the account may use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub context_window: Option<u64>,
    /// What a call costs relative to the vendor's base rate, for vendors that bill in
    /// credits (CodeBuddy's "x0.69 credits").
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub credit_multiplier: Option<f64>,
    /// Reasoning effort levels this model takes, lowest first, when the vendor reports them
    /// per model (`Some(vec![])` means none at all; `None` falls back to the plugin's list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub efforts: Option<Vec<String>>,
    /// Speed tiers this model offers besides the standard one (Codex `serviceTiers`:
    /// Fast, Ultrafast), when the vendor reports them. Empty for a vendor without any.
    #[serde(default)]
    pub speeds: Vec<ModelSpeed>,
}

/// One speed tier of a model: `id` is what the CLI takes (`priority`), `name` what it calls
/// the tier (`Fast`). The standard speed is no tier: it is no id at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelSpeed {
    pub id: String,
    pub name: String,
}

/// How a login is carried out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginCommand {
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Inherited variables the login tool must not see.
    #[serde(default)]
    pub env_remove: Vec<String>,
    /// Set when the command is a local server whose page carries the login, known before
    /// it starts. Such a server does not exit on its own: the hub opens this page, watches
    /// the account and stops the server once the login is done.
    #[serde(default)]
    pub serves: Option<String>,
    /// The tool opens the sign-in page itself, in the person's browser, and stays alive
    /// until the login is done. There is no page for the hub to show: it watches the
    /// account instead, and stops the tool once the account reports signed in.
    #[serde(default)]
    pub opens_browser: bool,
}

/// One vendor's accounts.
#[async_trait]
pub trait AccountProvider: Send + Sync {
    /// The provider name, matching the plugin it serves (e.g. `codex`).
    fn name(&self) -> &str;
    /// The CLI's own directory in the user's profile (`~/.codex`). CrossAgents never reads,
    /// writes or deletes it and no account may use it: it is only how an account that was
    /// registered on it by an older version is recognised and moved to a home of its own.
    fn default_home(&self) -> Option<PathBuf>;
    /// Every directory of the person's own that this provider's CLI uses when nothing moves
    /// it (`~/.claude`, and a `CLAUDE_CONFIG_DIR` that is set). Same rules as
    /// [`Self::default_home`]: only for recognising accounts that sit on one.
    fn user_homes(&self) -> Vec<PathBuf> {
        self.default_home().into_iter().collect()
    }
    /// Whether the hub may hold more than one account of this vendor. `false` for a vendor
    /// whose CLI only has the machine's own login (Antigravity, Cursor, CodeBuddy): it has
    /// exactly one account, [`Self::default_home`], and a second one is refused.
    fn multi_account(&self) -> bool {
        true
    }
    /// The files and directories of one conversation in this account's `home`, as paths
    /// relative to it: what the CLI needs to resume `session_id` there. Used to copy a
    /// conversation along when an account moves off the CLI's own directory. Only that
    /// session's own files; never a credential. Empty when the provider does not know.
    fn session_files(&self, _home: &Path, _session_id: &str) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Login state, plan, quota and credits. Never fails: problems go into `note`.
    async fn status(&self, account: &Account) -> AccountStatus;
    /// Per-session token use from the vendor's local logs, newest first.
    async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError>;
    /// The same, with each request's own time and tokens (`SessionUsage::requests`) for the
    /// vendors whose logs record them. The default drops that detail, so a caller falls back
    /// to session-day figures.
    async fn usage_sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        self.sessions(account).await
    }
    /// Models this account may use, best first. Empty if unknown.
    async fn models(&self, account: &Account) -> Vec<ModelInfo>;
    /// The command that logs this account in (interactive, usually opens a browser).
    fn login_command(&self, account: &Account) -> LoginCommand;
    /// For a login no command can carry out for the user (it happens inside the vendor's
    /// interactive CLI): what to type in a terminal, step by step. The hub then shows these
    /// instead of running [`Self::login_command`].
    fn manual_login(&self, _account: &Account) -> Option<Vec<String>> {
        None
    }
    /// Drops any status kept for this account, so the next [`Self::status`] asks the
    /// vendor (used while a login is being watched).
    fn forget_status(&self, _account: &Account) {}
    /// Environment for an agent process that uses this account.
    fn agent_env(&self, account: &Account) -> Vec<(String, String)>;
}

/// `zhang@gmail.com` -> `z***@gmail.com`.
pub fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((user, domain)) => {
            let first: String = user.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "***".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_email() {
        assert_eq!(mask_email("zhang@gmail.com"), "z***@gmail.com");
        assert_eq!(mask_email("nope"), "***");
    }

    #[test]
    fn old_accounts_have_no_api_and_an_api_account_round_trips_without_a_key() {
        let old = serde_json::json!({"id":"claude-old", "provider":"claude", "label":"old", "home":"/old", "created_at":"2026-10-30T00:00:00Z", "retired_field": "china"});
        let account: Account = serde_json::from_value(old).unwrap();
        assert_eq!(account.api, None);
        assert!(serde_json::to_value(&account).unwrap().get("api").is_none());
        let relay = serde_json::json!({"id":"relay", "provider":"claude", "label":"r", "home":"/r", "created_at":"2026-10-30T00:00:00Z",
            "api": {"base_url": "https://relay.example.com", "key_hint": "wxyz", "models": ["m1"]}});
        let account: Account = serde_json::from_value(relay.clone()).unwrap();
        assert_eq!(account.api.as_ref().unwrap().models, ["m1"]);
        assert_eq!(serde_json::to_value(&account).unwrap()["api"], relay["api"]);
    }

    #[test]
    fn the_relay_host_is_shown_without_credentials_port_or_path() {
        let api = |url: &str| AccountApi {
            base_url: url.to_owned(),
            key_hint: None,
            models: Vec::new(),
        };
        assert_eq!(api("https://relay.example.com/v1").host().as_deref(), Some("relay.example.com"));
        assert_eq!(api("http://user:pw@10.0.0.9:8080/x").host().as_deref(), Some("10.0.0.9"));
        assert_eq!(api("http://[::1]:3000").host().as_deref(), Some("::1"));
        assert!(api("http://127.0.0.1:3000").is_loopback());
        assert!(api("http://localhost/v1").is_loopback());
        assert!(!api("https://relay.example.com").is_loopback());
        assert_eq!(api("").host(), None);
    }

    #[test]
    fn a_stored_key_is_private_and_only_its_tail_is_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_api_key(dir.path()), None);
        write_api_key(dir.path(), "  sk-test-0123456789  ").unwrap();
        assert_eq!(read_api_key(dir.path()).as_deref(), Some("sk-test-0123456789"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(API_KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        remove_api_key(dir.path());
        assert_eq!(read_api_key(dir.path()), None);
        assert_eq!(api_key_hint("sk-test-0123456789").as_deref(), Some("6789"));
        assert_eq!(api_key_hint("short"), None);
    }

    #[test]
    fn inherited_routing_and_credential_variables_are_recognised() {
        for key in [
            "ANTHROPIC_BASE_URL",
            "anthropic_api_key",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CODEX_HOME",
            "QODER_CONFIG_DIR",
            "QODER_PERSONAL_ACCESS_TOKEN",
            "QODERCN_SERVICE_ACCOUNT_KEY",
        ] {
            assert!(is_inherited_account_env_key(key), "{key}");
        }
        // What Antigravity, Cursor and CodeBuddy find their machine login by is not touched.
        for key in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "HTTPS_PROXY",
            "CROSSAGENTS_EGRESS_POLICY",
            "CLAUDE_CODE_ENTRYPOINT",
            "CODEBUDDY_API_KEY",
            "CODEBUDDY_CONFIG_DIR",
            "CODEBUDDY_INTERNET_ENVIRONMENT",
            "CURSOR_API_KEY",
            "CURSOR_DATA_DIR",
            "AGENT_CLI_CREDENTIAL_STORE",
        ] {
            assert!(!is_inherited_account_env_key(key), "{key}");
        }
    }

    #[test]
    fn old_accounts_take_their_providers_egress_default_and_a_choice_round_trips() {
        let old = serde_json::json!({"id":"claude", "provider":"claude", "label":"old", "home":"/old", "created_at":"2026-10-30T00:00:00Z"});
        let account: Account = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(account.egress, None);
        assert_eq!(account.egress_policy(), EgressPolicy::ProxyOnly);
        let old: Account = serde_json::from_value(serde_json::json!({
            "id": "qoder", "provider": "qoder", "label": "old", "home": "/old",
            "created_at": "2026-10-30T00:00:00Z"
        }))
        .unwrap();
        assert_eq!(old.egress_policy(), EgressPolicy::AllowDirect);
        assert_eq!(EgressPolicy::default_for_provider("antigravity"), EgressPolicy::ProxyOnly);
        // An explicit choice is kept, including one that differs from the provider default.
        let mut data = serde_json::json!({"id":"claude", "provider":"claude", "label":"old", "home":"/old", "created_at":"2026-10-30T00:00:00Z"});
        data["egress"] = "allow_direct".into();
        let account: Account = serde_json::from_value(data).unwrap();
        assert_eq!(account.egress_policy(), EgressPolicy::AllowDirect);
        assert_eq!(
            serde_json::to_value(&account).unwrap()["egress"],
            "allow_direct"
        );
    }

    #[test]
    fn the_egress_marker_in_a_sessions_env_is_read() {
        let env = [(EGRESS_ENV.to_owned(), "allow_direct".to_owned())];
        assert_eq!(
            EgressPolicy::from_env(&env),
            Some(EgressPolicy::AllowDirect)
        );
        assert_eq!(EgressPolicy::from_env(&[]), None);
        assert_eq!(
            EgressPolicy::from_env(&[(EGRESS_ENV.to_owned(), "nonsense".to_owned())]),
            None
        );
    }

    #[test]
    fn totals_add_and_hit_rate() {
        let mut a = TokenTotals {
            sessions: 1,
            input_tokens: 100,
            cached_input_tokens: 40,
            ..Default::default()
        };
        a.add(&TokenTotals {
            sessions: 1,
            input_tokens: 100,
            cached_input_tokens: 60,
            ..Default::default()
        });
        assert_eq!(a.sessions, 2);
        assert!((a.cache_hit_rate() - 0.5).abs() < 1e-9);
        assert_eq!(TokenTotals::default().cache_hit_rate(), 0.0);
    }
}
