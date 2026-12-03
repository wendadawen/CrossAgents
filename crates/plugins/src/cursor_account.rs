//! Cursor accounts. The CLI keeps one login per user of the
//! machine: `agent status --format json` reads it and says who it is (`userInfo.email`).
//! The quota comes from the same login: the CLI's login file (`auth.json`) carries an
//! access token, and Cursor's private dashboard endpoint
//! (`aiserver.v1.DashboardService/GetCurrentPeriodUsage`) answers with how much of the
//! billing period is used. That endpoint is undocumented, so every field in its answer is
//! optional here: a field that is missing or renamed leaves that part of the quota empty
//! rather than failing the account page.
//!
//! Login is `agent login` with `NO_OPEN_BROWSER=1`: it prints the page on stdout (measured
//! through a pipe, so the hub can read it) and then polls the Cursor API until the page is
//! done, then exits. Models are `agent models`, whose text list the description's fallback
//! list stands in for when the login cannot list them.
//!
//! There is exactly one account: the machine's own login. A second one is refused
//! ([`AccountProvider::multi_account`]).

mod parse;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, DataSource, EgressPolicy, LoginCommand,
    ModelInfo, SessionUsage, mask_email,
};
use crossagents_drivers::locate::os_name;
use crossagents_drivers::process::{
    hide_console, resolve_program, system_proxy_env, without_internal_env,
};
use serde_json::Value;

use crate::account_common::{CliLookup, blank_account_status};
use parse::{apply_period_usage, millis, models_of};

/// The CLI is asked at most this often per account.
const LIVE_TTL: Duration = Duration::from_secs(60);
/// A status or model list that takes longer is treated as failed: both answer offline.
const CLI_TIMEOUT: Duration = Duration::from_secs(20);

/// Cursor's private dashboard read: the plan's usage for the current billing period. It is
/// not part of the CLI's documented surface, so the caller treats every answer as optional.
const USAGE_URL: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const USER_AGENT: &str = concat!("CrossAgents/", env!("CARGO_PKG_VERSION"));

const NOT_INSTALLED: &str =
    "the Cursor CLI is not installed (irm 'https://cursor.com/install?win32=true' | iex)";

/// Machine-login probe/login env keys stripped from parent shells so ambient API tokens do
/// not override Cursor's browser/keychain login checks or interactive login.
const CURSOR_AUTH_ENV_KEYS: [&str; 2] = ["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"];

fn cursor_auth_env_removals() -> Vec<OsString> {
    let mut keys: Vec<OsString> = CURSOR_AUTH_ENV_KEYS.iter().map(OsString::from).collect();
    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str()
            && CURSOR_AUTH_ENV_KEYS
                .iter()
                .any(|target| name.eq_ignore_ascii_case(target))
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    keys
}

/// Cached status read alongside the discovered models.
type LiveEntry = (AccountStatus, Vec<ModelInfo>);

pub struct CursorAccounts {
    /// How to run the CLI.
    command: CliLookup,
    live: crate::status_cache::ProxyAwareTtlCache<LiveEntry>,
}

impl Default for CursorAccounts {
    fn default() -> Self {
        Self {
            command: CliLookup::live("cursor"),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
        }
    }
}

impl CursorAccounts {
    #[cfg(test)]
    pub(crate) fn new(command: Option<Vec<String>>) -> Self {
        Self {
            command: CliLookup::Fixed(command),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
        }
    }

    fn command(&self) -> Option<Vec<String>> {
        self.command.command()
    }

    /// Builds the child command for `args`, stripping inherited vendor/account credentials so
    /// parent-shell `CURSOR_API_KEY`/`CURSOR_AUTH_TOKEN` never leaks into CLI probes.
    async fn build_command(
        &self,
        account: &Account,
        args: &[&str],
    ) -> Result<tokio::process::Command, String> {
        let Some(command) = self.command() else {
            return Err(NOT_INSTALLED.into());
        };
        crate::resolve_proxy_for_egress(
            account.proxy.as_deref(),
            account.egress.unwrap_or(EgressPolicy::AllowDirect),
        )
        .await?;
        let (program, rest) = command
            .split_first()
            .ok_or_else(|| "empty Cursor command".to_owned())?;
        let program_path = resolve_program(program);
        let mut child = tokio::process::Command::new(&program_path);
        child.args(rest).args(args);
        crossagents_drivers::process::strip_inherited_account_env(&mut child);
        for key in cursor_auth_env_removals() {
            child.env_remove(key);
        }
        let mut env = crate::proxy_env_with_base(
            system_proxy_env(),
            account.proxy.as_deref(),
            account.egress,
        );
        crossagents_drivers::socks5_bridge::rewrite_proxy_env(&mut env)
            .await
            .map_err(|e| e.to_string())?;
        let clean_env = without_internal_env(&env);
        for (key, value) in &clean_env {
            if value.is_empty() {
                child.env_remove(key);
            } else {
                child.env(key, value);
            }
        }
        crossagents_drivers::process::apply_cli_path_with_env(
            &mut child,
            &program_path,
            &clean_env,
        );
        child
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        hide_console(&mut child);
        Ok(child)
    }

    /// The CLI's answer to `args`, as text. An empty-value env entry means "do not let the
    /// child see this variable".
    async fn output(&self, account: &Account, args: &[&str]) -> Result<String, String> {
        let mut child = self.build_command(account, args).await?;
        let output = match crossagents_drivers::process::output_with_timeout(
            &mut child,
            CLI_TIMEOUT,
        )
        .await
        {
            Ok(output) => output,
            Err(crossagents_drivers::process::TimedOutputError::TimedOut) => {
                return Err(format!(
                    "`agent {}` did not answer in {} s",
                    args.join(" "),
                    CLI_TIMEOUT.as_secs()
                ));
            }
            Err(crossagents_drivers::process::TimedOutputError::Io(e)) => {
                return Err(format!("cannot run the Cursor CLI: {e}"));
            }
        };
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            let err = err.trim();
            return Err(if err.is_empty() {
                format!("`agent {}` failed ({})", args.join(" "), output.status)
            } else {
                format!("`agent {}` failed: {err}", args.join(" "))
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn read_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
        let mut status = blank_account_status();
        let answer = match self.output(account, &["status", "--format", "json"]).await {
            Ok(text) => text,
            Err(err) => {
                status.note = Some(err);
                status.login_unknown = true;
                return (status, Vec::new());
            }
        };
        let Ok(value) = serde_json::from_str::<Value>(&answer) else {
            status.note = Some(format!(
                "unexpected answer to `agent status`: {}",
                answer.trim()
            ));
            status.login_unknown = true;
            return (status, Vec::new());
        };
        read_status_json(&mut status, &value);
        let team_id = millis(value.pointer("/userInfo/teamId")).filter(|&id| id > 0);
        let team_name = value
            .pointer("/userInfo/teamName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if status.logged_in {
            apply_usage_result(
                &mut status,
                self.current_period_usage(account, team_id).await,
            );
            // The plan is only a label here; a CLI that cannot say it leaves it empty.
            if status.plan.is_none() {
                status.plan = self.read_plan(account).await;
            }
            if let Some(name) = team_name {
                status.plan = Some(match status.plan.take() {
                    Some(existing) if existing.contains(&name) => existing,
                    Some(existing) => format!("{existing} ({name})"),
                    None => format!("Team ({name})"),
                });
            }
        }
        let models = if status.logged_in {
            self.read_models(account).await
        } else {
            Vec::new()
        };
        (status, models)
    }

    /// The models the login may use, as the CLI lists them; empty when the CLI
    /// has not reported any models yet.
    async fn read_models(&self, account: &Account) -> Vec<ModelInfo> {
        match self.output(account, &["models"]).await {
            Ok(text) => models_of(&text),
            Err(_) => Vec::new(),
        }
    }

    /// The CLI's login file for the machine-wide login.
    fn auth_file(&self) -> Option<PathBuf> {
        auth_file_in(os_name(), |key| std::env::var(key).ok())
    }

    async fn read_access_token(&self) -> Result<String, String> {
        if let Some(path) = self.auth_file() {
            match tokio::fs::read_to_string(&path).await {
                Ok(text) => {
                    let login: Value = serde_json::from_str(&text)
                        .map_err(|_| "the Cursor login file is not JSON".to_owned())?;
                    if let Some(token) = access_token(&login) {
                        return Ok(token.to_owned());
                    }
                    #[cfg(not(target_os = "macos"))]
                    return Err("the Cursor login file has no access token".to_owned());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot read the Cursor login file: {e}")),
            }
        }
        #[cfg(target_os = "macos")]
        if self.command.is_live() {
            return read_macos_keychain_token().await;
        }
        Err("no Cursor login file (log in first)".to_owned())
    }

    /// The plan's usage for the current billing period, from Cursor's dashboard endpoint.
    /// The login token goes into this request's header and nowhere else; errors name the
    /// request, never the token.
    async fn current_period_usage(
        &self,
        account: &Account,
        team_id: Option<i64>,
    ) -> Result<Value, String> {
        let token = self.read_access_token().await?;
        let http = crate::http_client_for_egress_async(
            account.proxy.as_deref(),
            account.egress.unwrap_or(EgressPolicy::AllowDirect),
            CLI_TIMEOUT,
            Some(USER_AGENT),
        )
        .await?;
        let body = match team_id {
            Some(id) => serde_json::json!({ "teamId": id, "includePooledUsage": true }),
            None => serde_json::json!({}),
        };
        let answer = tokio::time::timeout(CLI_TIMEOUT, async {
            let response = http
                .post(USAGE_URL)
                .header("Content-Type", "application/json")
                .header("Connect-Protocol-Version", "1")
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await
                .map_err(|e| e.without_url().to_string())?;
            let code = response.status();
            if code == reqwest::StatusCode::UNAUTHORIZED {
                return Err("the Cursor login has expired; log in again".to_owned());
            }
            if !code.is_success() {
                return Err(format!("the usage request failed: HTTP {code}"));
            }
            response
                .json::<Value>()
                .await
                .map_err(|e| e.without_url().to_string())
        })
        .await
        .map_err(|_| {
            format!(
                "the usage request did not answer in {} s",
                CLI_TIMEOUT.as_secs()
            )
        })??;
        Ok(answer)
    }

    /// `agent about`'s `subscriptionTier`, when the CLI knows the command. A label only:
    /// every failure leaves the plan empty rather than failing the account.
    async fn read_plan(&self, account: &Account) -> Option<String> {
        let text = self
            .output(account, &["about", "--format", "json"])
            .await
            .ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let tier = value.get("subscriptionTier")?.as_str()?.trim();
        (!tier.is_empty()).then(|| tier.to_owned())
    }
}

/// Login state and the account's identity from `agent status --format json`. The file holds
/// tokens next to these fields; none of them is read here.
fn read_status_json(status: &mut AccountStatus, value: &Value) {
    let authenticated = value.get("isAuthenticated").and_then(Value::as_bool);
    status.logged_in = authenticated.unwrap_or(false);
    // An answer without the field says nothing about the login.
    status.login_unknown = authenticated.is_none();
    status.auth_mode = status.logged_in.then(|| "cursor".to_owned());
    status.email = value
        .pointer("/userInfo/email")
        .and_then(Value::as_str)
        .map(mask_email);
    status.source = Some(DataSource::Live);
    status.as_of = Some(Utc::now());
    status.note = if status.logged_in {
        // The CLI's own words when it could not fetch the profile ("Logged in (unable to
        // fetch user details)"); nothing when it could.
        value
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
    } else {
        Some("not logged in".to_owned())
    };
}

/// The CLI's login file on `os`, with `var` answering the variables that place it:
/// `%APPDATA%\Cursor\auth.json`, `$XDG_CONFIG_HOME/cursor/auth.json` (or
/// `~/.config/cursor/auth.json`), and `~/.cursor/auth.json`. `var` is the isolated
/// account's overrides when it has them, the process's own values otherwise.
fn auth_file_in(os: &str, var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let (base, dir) = match os {
        "windows" => (PathBuf::from(var("APPDATA")?), "Cursor"),
        "macos" => (PathBuf::from(var("HOME")?), ".cursor"),
        _ => {
            let base = match var("XDG_CONFIG_HOME") {
                Some(dir) => PathBuf::from(dir),
                None => PathBuf::from(var("HOME")?).join(".config"),
            };
            (base, "cursor")
        }
    };
    Some(base.join(dir).join("auth.json"))
}

/// The token the CLI keeps in its login file. Only the access token is read: nothing here
/// refreshes or writes credentials.
fn access_token(login: &Value) -> Option<&str> {
    login
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// A quota read's outcome: applied when the endpoint answered, a short note when it did
/// not. Login state, identity and provenance are never touched here.
fn apply_usage_result(status: &mut AccountStatus, usage: Result<Value, String>) {
    match usage {
        Ok(value) => apply_period_usage(status, &value),
        Err(reason) => {
            let note = format!("cannot read the quota: {reason}");
            status.note = Some(match status.note.take() {
                Some(existing) if !existing.is_empty() => format!("{existing}; {note}"),
                _ => note,
            });
        }
    }
}

/// Reads the default macOS Cursor CLI login token stored in the user's login keychain.
#[cfg(target_os = "macos")]
async fn read_macos_keychain_token() -> Result<String, String> {
    let mut child = tokio::process::Command::new("/usr/bin/security");
    child
        .args([
            "find-generic-password",
            "-a",
            "cursor-user",
            "-s",
            "cursor-access-token",
            "-w",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = match crossagents_drivers::process::output_with_timeout(
        &mut child,
        Duration::from_secs(10),
    )
    .await
    {
        Ok(output) => output,
        Err(crossagents_drivers::process::TimedOutputError::TimedOut) => {
            return Err("macOS 钥匙串读取超时（可能正在等待权限确认）".to_owned());
        }
        Err(crossagents_drivers::process::TimedOutputError::Io(e)) => {
            return Err(format!("无法读取 macOS 钥匙串：{e}"));
        }
    };
    if !output.status.success() {
        return Err("macOS 钥匙串未授权或未找到 Cursor 登录凭证".to_owned());
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let token = decode_keychain_password(&raw);
    if token.is_empty() {
        return Err("macOS 钥匙串中的 Cursor 登录凭证为空".to_owned());
    }
    Ok(token)
}

#[cfg(target_os = "macos")]
fn decode_keychain_password(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with("eyJ")
        && trimmed.len() >= 16
        && trimmed.len().is_multiple_of(2)
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let mut bytes = Vec::with_capacity(trimmed.len() / 2);
        for chunk in trimmed.as_bytes().as_chunks::<2>().0 {
            if let Ok(hex) = std::str::from_utf8(chunk)
                && let Ok(byte) = u8::from_str_radix(hex, 16)
            {
                bytes.push(byte);
            }
        }
        if bytes.len() == trimmed.len() / 2
            && let Ok(decoded) = String::from_utf8(bytes)
        {
            return decoded.trim().to_owned();
        }
    }
    trimmed.to_owned()
}

// usage and model list parsing lives in `parse.rs`

#[async_trait]
impl AccountProvider for CursorAccounts {
    fn name(&self) -> &str {
        "cursor"
    }

    fn multi_account(&self) -> bool {
        false
    }

    /// `~/.cursor` (or `CURSOR_DATA_DIR`): the CLI's own directory, whose login is the
    /// machine's.
    fn default_home(&self) -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("CURSOR_DATA_DIR") {
            return Some(PathBuf::from(dir));
        }
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home).join(".cursor"))
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some((status, _)) = self.live.get(account) {
            return status;
        }
        let (status, models) = self.read_status(account).await;
        // An unknown login is a failed probe, not a fact: ask again next time.
        if !status.login_unknown {
            self.live.insert(account, (status.clone(), models));
        }
        status
    }

    /// Cursor keeps conversations, not token counts: the CLI reports none locally and its
    /// event stream has no usage, so there is nothing to count.
    async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }

    /// The models the CLI listed when the status was last read; empty when none were probed.
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        if !self.live.contains(account) {
            self.status(account).await;
        }
        self.live
            .get_any(account)
            .map(|(_, models)| models)
            .unwrap_or_default()
    }

    /// `agent login`, told not to open the browser: it prints the page on stdout and waits
    /// until it is done, so the hub can hand the link to the GUI.
    fn login_command(&self, account: &Account) -> LoginCommand {
        let mut command = self.command().unwrap_or_else(|| vec!["agent".into()]);
        command.push("login".into());
        let mut combined = vec![("NO_OPEN_BROWSER".to_owned(), "1".to_owned())];
        // The login is the browser's, whatever the hub's environment says.
        for key in cursor_auth_env_removals() {
            if let Ok(name) = key.into_string() {
                combined.push((name, String::new()));
            }
        }
        let (env, env_remove) = crate::login_env_with_proxy(combined, account.proxy.as_deref());
        LoginCommand {
            command,
            env,
            env_remove,
            serves: None,
            opens_browser: false,
        }
    }

    fn forget_status(&self, account: &Account) {
        self.live.invalidate_home(&account.home);
    }

    fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
