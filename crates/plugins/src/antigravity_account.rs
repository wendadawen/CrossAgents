//! Antigravity CLI accounts. The CLI signs in with a
//! Google account and keeps the credential in the OS keyring — not under `~/.gemini` — so a
//! machine has one Antigravity login: another account's home does not change who is signed
//! in, and `HOME` isolation cannot separate two of them.
//!
//! Signing in is `crossagents agy-login`: `agy acp --login` prints a Google link and reads
//! the pasted code from its stdin, so the helper serves a page for exactly that. The hub
//! hands the page's address to the GUI as the login page and watches the account until the
//! CLI reports a sign-in.
//!
//! Quota and plan come from the CLI's own headless `/usage` and `/credits` reports,
//! without reading or exporting the keyring credential. There are no
//! session files with token counts — per-turn tokens come from the driver's event stream.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, Credits, DataSource, EgressPolicy,
    LimitGroup, LoginCommand, ModelInfo, RateWindow, SessionUsage, mask_email,
};
#[cfg(not(windows))]
use crossagents_drivers::antigravity_native::prepare_query;
use crossagents_drivers::antigravity_native::wire::parse_models;
use crossagents_drivers::locate::Cli;
#[cfg(not(windows))]
use crossagents_drivers::process::apply_proxy_env;
use crossagents_drivers::process::explicit_proxy_env;
#[cfg(windows)]
use crossagents_drivers::process::proxy_env_for;
use crossagents_drivers::process::resolve_program;
use serde_json::Value;

/// Live status is refreshed at most this often.
const LIVE_TTL: Duration = Duration::from_secs(60);
/// `agy models` that takes longer is treated as failed.
const CLI_TIMEOUT: Duration = Duration::from_secs(20);

const NOT_INSTALLED: &str =
    "the Antigravity CLI is not installed (irm https://antigravity.google/cli/install.ps1 | iex)";

/// The CLI's logs under `<home>/.gemini/antigravity-cli/log/cli-*.log`: only the last
/// `LOG_TAIL` bytes of each are read, and at most `LOG_FILES_CHECKED` of the newest.
const LOG_TAIL: u64 = 256 * 1024;
const LOG_FILES_CHECKED: usize = 8;

const SIGN_IN_NOTE: &str =
    "还没有登录：点「登录」会打开一个本地页面，里面有 Google 授权链接，把授权码粘进去就完成";

enum CliLookup {
    /// Look up the CLI on demand so an install while the hub runs is picked up.
    Live(Option<Cli>),
    /// A fixed command (or `None` to simulate an uninstalled CLI) for tests.
    Fixed(Option<Vec<String>>),
}

pub struct AntigravityAccounts {
    /// How to run the CLI.
    cli: CliLookup,
    /// How to start the login helper (`<crossagents> agy-login`), when the hub has one.
    login: Option<Vec<String>>,
    live: crate::status_cache::ProxyAwareTtlCache<AccountStatus>,
    model_epoch: std::sync::atomic::AtomicU64,
    model_cache: tokio::sync::Mutex<Option<(Instant, String, Vec<ModelInfo>)>>,
    model_inflight: StdMutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}

impl Default for AntigravityAccounts {
    fn default() -> Self {
        Self::with_login(None)
    }
}

impl AntigravityAccounts {
    pub fn new(cli: Option<Vec<String>>, login: Option<Vec<String>>) -> Self {
        Self {
            cli: CliLookup::Fixed(cli),
            login,
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            model_epoch: std::sync::atomic::AtomicU64::new(0),
            model_cache: tokio::sync::Mutex::default(),
            model_inflight: StdMutex::default(),
        }
    }

    /// Uses the built-in Antigravity description, resolving the CLI on demand so a CLI
    /// installed after the hub started is found without restarting the hub.
    pub fn with_login(login: Option<Vec<String>>) -> Self {
        Self {
            cli: CliLookup::Live(crate::builtin::cli("antigravity")),
            login,
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            model_epoch: std::sync::atomic::AtomicU64::new(0),
            model_cache: tokio::sync::Mutex::default(),
            model_inflight: StdMutex::default(),
        }
    }

    fn command(&self) -> Option<Vec<String>> {
        match &self.cli {
            CliLookup::Live(cli) => cli.as_ref().and_then(Cli::command),
            CliLookup::Fixed(cli) => cli.clone(),
        }
    }

    fn cache_key(&self, account: &Account) -> String {
        format!(
            "{}:{}",
            self.model_epoch.load(std::sync::atomic::Ordering::SeqCst),
            account_key(account)
        )
    }

    /// Captures a bounded CLI query. `models` may exit 1 when signed out; headless
    /// reports may return a structured error envelope on a non-zero exit.
    async fn run(&self, account: &Account, args: &[&str]) -> Result<(String, String), String> {
        let Some(command) = self.command() else {
            return Err(NOT_INSTALLED.into());
        };
        let (program, rest) = command
            .split_first()
            .ok_or_else(|| "empty Antigravity command".to_owned())?;
        let resolved_proxy = crate::resolve_proxy_for_egress(
            account.proxy.as_deref(),
            account.egress.unwrap_or(EgressPolicy::AllowDirect),
        )
        .await?;
        #[cfg(windows)]
        let (stdout, stderr, success) = {
            let mut all_args: Vec<String> = rest.to_vec();
            all_args.extend(args.iter().map(|s| (*s).to_owned()));
            let mut env = proxy_env_for(resolved_proxy.as_deref());
            env.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));
            let mut launched = crossagents_drivers::launch::launch(
                crossagents_drivers::launch::LaunchSpec {
                    program: resolve_program(program),
                    args: all_args,
                    cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                    env,
                    label: format!("agy {}", args.join(" ")),
                    ..crossagents_drivers::launch::LaunchSpec::default()
                },
            )
            .await
            .map_err(|e| format!("cannot run the Antigravity CLI: {e}"))?;
            drop(launched.stdin);
            let mut out_buf = Vec::new();
            let read_res = tokio::time::timeout(CLI_TIMEOUT, async {
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut launched.stdout, &mut out_buf)
                    .await;
                launched.process.wait().await
            })
            .await;
            let exit = match read_res {
                Ok(exit) => exit,
                Err(_) => {
                    launched.process.start_kill();
                    let _ = launched.process.exit_within(Duration::from_secs(2)).await;
                    return Err(format!(
                        "`agy {}` did not answer in {} s",
                        args.join(" "),
                        CLI_TIMEOUT.as_secs()
                    ));
                }
            };
            let stderr = launched.stderr.text().await;
            let stdout = String::from_utf8_lossy(&out_buf).into_owned();
            (stdout, stderr, exit.and_then(|info| info.code) == Some(0))
        };
        #[cfg(not(windows))]
        let (stdout, stderr, success) = {
            let program_path = resolve_program(program);
            let mut child = tokio::process::Command::new(&program_path);
            child
                .args(rest)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            crossagents_drivers::process::apply_cli_path(&mut child, &program_path);
            apply_proxy_env(&mut child, resolved_proxy.as_deref());
            prepare_query(&mut child);
            let output = match crossagents_drivers::process::output_with_timeout(
                &mut child,
                CLI_TIMEOUT,
            )
            .await
            {
                Ok(output) => output,
                Err(crossagents_drivers::process::TimedOutputError::TimedOut) => {
                    return Err(format!(
                        "`agy {}` did not answer in {} s",
                        args.join(" "),
                        CLI_TIMEOUT.as_secs()
                    ));
                }
                Err(crossagents_drivers::process::TimedOutputError::Io(e)) => {
                    return Err(format!("cannot run the Antigravity CLI: {e}"));
                }
            };
            (
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
                output.status.success(),
            )
        };
        let text = format!("{stdout}\n{stderr}");
        if !success
            && !text.to_ascii_lowercase().contains("sign in")
            && args == ["models"]
        {
            return Err(format!("Antigravity model query failed: {}", text.trim()));
        }
        Ok((stdout, stderr))
    }

    /// Whether the CLI is signed in, and what it lists. Signed out is the CLI saying so:
    /// `agy models` answers `Please sign in to view available models.`
    async fn probe(&self, account: &Account) -> (bool, Vec<ModelInfo>, Option<String>) {
        let (stdout, stderr) = match self.run(account, &["models"]).await {
            Ok(answer) => answer,
            Err(err) => return (false, Vec::new(), Some(err)),
        };
        let text = format!("{stdout}\n{stderr}");
        let signed_out = text.to_ascii_lowercase().contains("sign in");
        let models: Vec<ModelInfo> = parse_models(&stdout)
            .into_iter()
            .map(|id| ModelInfo {
                context_window: None,
                name: id.clone(),
                id,
                description: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
            })
            .collect();
        let note = if signed_out {
            Some(SIGN_IN_NOTE.to_owned())
        } else {
            // Not signed out and nothing listed: the CLI's own line says why (a network
            // failure, a model list it could not fetch).
            text.lines()
                .find(|line| line.trim_start().starts_with("Error:"))
                .map(|line| line.trim().to_owned())
        };
        let note = note.or_else(|| {
            models
                .is_empty()
                .then(|| format!("Antigravity did not return a model list: {}", text.trim()))
        });
        (!signed_out && !models.is_empty(), models, note)
    }

    async fn report(&self, account: &Account, command: &str) -> Result<Value, String> {
        let (stdout, stderr) = self
            .run(account, &["-p", command, "--output-format", "json"])
            .await?;
        let value: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
            if stderr.trim().is_empty() {
                format!("Antigravity {command}: unexpected report")
            } else {
                format!("Antigravity {command}: {}", stderr.trim())
            }
        })?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(format!("Antigravity {command}: {error}"));
        }
        Ok(value)
    }
}

#[async_trait]
impl AccountProvider for AntigravityAccounts {
    fn name(&self) -> &str {
        "antigravity"
    }

    fn multi_account(&self) -> bool {
        false
    }

    fn default_home(&self) -> Option<PathBuf> {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home))
    }

    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some(status) = self.live.get(account)
            && !(status.note.as_deref() == Some(NOT_INSTALLED) && self.command().is_some())
        {
            return status;
        }
        let (logged_in, _, note) = self.probe(account).await;
        // Signed out is the CLI saying so; anything else that is not signed in (it did not
        // run, did not answer in time, listed nothing) says nothing about the login.
        let login_unknown = !logged_in && note.as_deref() != Some(SIGN_IN_NOTE);
        let mut status = AccountStatus {
            logged_in,
            auth_mode: logged_in.then(|| "google".to_owned()),
            // The credential is in the keyring; the CLI's log names the account it signed in as.
            email: account_email(&account.home, logged_in),
            plan: None,
            subscription_until: None,
            rate_limits: Vec::new(),
            limit_reached: false,
            credits: None,
            limits: Vec::new(),
            reset_credits: Vec::new(),
            source: None,
            as_of: None,
            note,
            login_unknown,
        };
        if logged_in {
            let (quota, credits) = tokio::join!(
                self.report(account, "/usage"),
                self.report(account, "/credits")
            );
            let mut notes = Vec::new();
            match quota.and_then(|value| apply_quota(&mut status, &value)) {
                Ok(()) => {}
                Err(error) => notes.push(error),
            }
            match credits.and_then(|value| apply_credits(&mut status, &value)) {
                Ok(()) => {}
                Err(error) => notes.push(error),
            }
            status.note = (!notes.is_empty()).then(|| notes.join("\n"));
        }
        status.note = status.note.map(eligibility_note);
        self.live.insert(account, status.clone());
        status
    }

    /// Nothing to count locally: `agy` keeps conversations in its own store without token
    /// counts. The driver reports each turn's usage from the event stream instead.
    async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }

    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        // Model discovery never runs headless /usage or /credits reports. Concurrent
        // pickers share a query per key, without holding `model_cache` across `probe`.
        let key = self.cache_key(account);
        if let Some((at, cached_key, models)) = self.model_cache.lock().await.as_ref()
            && *cached_key == key
            && at.elapsed() < LIVE_TTL
        {
            return models.clone();
        }
        let inflight = {
            let mut map = crate::lock_unpoisoned(&self.model_inflight);
            map.retain(|_, lock| lock.strong_count() > 0);
            if let Some(lock) = map.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                map.insert(key.clone(), Arc::downgrade(&lock));
                lock
            }
        };
        let _flight = inflight.lock().await;
        let key_now = self.cache_key(account);
        if let Some((at, cached_key, models)) = self.model_cache.lock().await.as_ref()
            && *cached_key == key_now
            && at.elapsed() < LIVE_TTL
        {
            return models.clone();
        }
        let (_, models, note) = self.probe(account).await;
        if self.cache_key(account) == key_now {
            let mut cache = self.model_cache.lock().await;
            if !models.is_empty() {
                *cache = Some((Instant::now(), key_now, models.clone()));
                return models;
            }
            if note.as_deref() == Some(SIGN_IN_NOTE) {
                *cache = Some((Instant::now(), key_now, Vec::new()));
            }
        }
        if !models.is_empty() {
            models
        } else {
            Vec::new()
        }
    }

    /// `<crossagents> agy-login --command <agy> --port <n>`: the helper serves the page the
    /// GUI opens, and writes the pasted code into `agy acp --login`. The hub watches the
    /// account until the CLI reports a sign-in.
    fn login_command(&self, account: &Account) -> LoginCommand {
        let port = free_port().unwrap_or(8323);
        let mut command = self.login.clone().unwrap_or_else(|| {
            vec![
                std::env::current_exe()
                    .map(|exe| exe.display().to_string())
                    .unwrap_or_else(|_| "crossagents".into()),
                "agy-login".into(),
            ]
        });
        // `--command` takes everything after it, so the port goes first.
        command.push("--port".into());
        command.push(port.to_string());
        command.push("--command".into());
        match self.command() {
            Some(cli) => command.extend(cli),
            None => command.push("agy".into()),
        }
        let (env, env_remove) = crate::login_env_with_proxy(Vec::new(), account.proxy.as_deref());
        LoginCommand {
            command,
            env,
            env_remove,
            serves: Some(format!("http://127.0.0.1:{port}/")),
            opens_browser: false,
        }
    }

    fn forget_status(&self, _account: &Account) {
        self.live.clear();
        // A login or plugin change invalidates both query paths, including a running read.
        self.model_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The credential is in the OS keyring, not in the account's home, so only an explicit
    /// proxy override is carried in the environment.
    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        explicit_proxy_env(account.proxy.as_deref())
    }
}

/// The masked Google account of a signed-in CLI, from its log. Nothing when signed out.
fn account_email(home: &Path, logged_in: bool) -> Option<String> {
    logged_in
        .then(|| login_email(home))
        .flatten()
        .map(|email| mask_email(&email))
}

/// The address the CLI last signed in as, from the newest logs that record a sign-in.
fn login_email(home: &Path) -> Option<String> {
    let dir = home.join(".gemini").join("antigravity-cli").join("log");
    let mut logs: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("cli-") && name.ends_with(".log")
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    logs.iter()
        .take(LOG_FILES_CHECKED)
        .find_map(|(_, path)| last_login_in_tail(path))
}

/// The last sign-in line in the end of one log file.
fn last_login_in_tail(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    text.lines().filter_map(login_email_of_line).next_back()
}

/// The address on a `OAuth: authenticated successfully as <email>` or
/// `applyAuthResult: email=<email>` line.
fn login_email_of_line(line: &str) -> Option<String> {
    let rest = ["OAuth: authenticated successfully as ", "applyAuthResult: email="]
        .iter()
        .find_map(|marker| line.find(*marker).map(|at| &line[at + marker.len()..]))?;
    let rest = rest.trim_start_matches(['"', '\'']);
    let email: String = rest
        .chars()
        .take_while(|&c| {
            !c.is_whitespace() && !matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '<' | '>')
        })
        .collect();
    let email = email.trim_end_matches('.');
    let (user, domain) = email.split_once('@')?;
    (!user.is_empty() && domain.contains('.')).then(|| email.to_owned())
}

fn account_key(account: &Account) -> String {
    serde_json::to_string(account)
        .unwrap_or_else(|_| format!("{}:{}:{:?}", account.id, account.home.display(), account.proxy))
}

fn eligibility_note(original: String) -> String {
    let lower = original.to_ascii_lowercase();
    if !(lower.contains("eligibility")
        || lower.contains("ineligible")
        || lower.contains("not eligible"))
    {
        return original;
    }
    format!(
        "{original}\nAntigravity 资格由 Google 判定；美国代理出口不保证账号地区资格。请登录 https://policies.google.com/terms 查看账号关联国家；若有误，可通过 https://policies.google.com/country-association-form 申请更正。年龄及账号类型也可能影响资格。此提示未验证账号地区，也不代表拒绝已解决。官方 FAQ：https://antigravity.google/docs/faq"
    )
}

/// Unwraps `agy -p /usage --output-format json` / `/credits` printmode envelopes
/// (`{"status":"SUCCESS","command":{"name":"usage","data":{...}}}`), while still accepting a
/// bare payload object directly.
fn command_data(value: &Value) -> &Value {
    value.pointer("/command/data").unwrap_or(value)
}

/// Maps `agy`'s explicit bucket `window` token (`"5h"`, `"weekly"`, …) to seconds without
/// guessing from reset timestamps.
fn bucket_window_seconds(bucket: &Value) -> Option<u64> {
    match bucket.get("window").and_then(Value::as_str) {
        Some("5h") => Some(5 * 3600),
        Some("weekly") => Some(7 * 24 * 3600),
        Some("daily" | "24h") => Some(24 * 3600),
        _ => None,
    }
}

/// The CLI's printmode quotaJSON -> groupJSON -> bucketJSON. Missing numeric values
/// remain unknown; an amount without a total cannot be turned into a percentage.
fn apply_quota(status: &mut AccountStatus, value: &Value) -> Result<(), String> {
    let data = command_data(value);
    let groups = data
        .get("groups")
        .and_then(Value::as_array)
        .ok_or("Antigravity /usage: no quota groups in report")?;
    for (index, group) in groups.iter().enumerate() {
        let name = group
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Antigravity");
        let mut windows = Vec::new();
        for bucket in group
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(fraction) = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
            else {
                continue;
            };
            let label = bucket
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| bucket.get("window").and_then(Value::as_str))
                .unwrap_or(name);
            windows.push(RateWindow {
                name: label.to_owned(),
                used_percent: (1.0 - fraction) * 100.0,
                window_seconds: bucket_window_seconds(bucket),
                resets_at: bucket
                    .get("reset_time")
                    .and_then(Value::as_str)
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|at| at.with_timezone(&Utc)),
                remaining: None,
                total: None,
            });
        }
        if windows.is_empty() {
            continue;
        }
        let reached = windows.iter().any(|window| window.used_percent >= 100.0);
        status.limits.push(LimitGroup {
            id: format!("antigravity-{index}"),
            name: Some(name.to_owned()),
            // Groups cover several model families; their display names are not model IDs.
            model: None,
            windows,
            reached,
        });
    }
    // The summary shows the most constrained group, while details retain every group.
    if let Some(group) = status.limits.iter().max_by(|a, b| {
        let fullest = |group: &LimitGroup| {
            group
                .windows
                .iter()
                .map(|w| w.used_percent)
                .fold(0.0, f64::max)
        };
        fullest(a).total_cmp(&fullest(b))
    }) {
        status.rate_limits = group.windows.clone();
    }
    // A depleted model group does not exhaust the account's other groups.
    status.limit_reached = !status.limits.is_empty() && status.limits.iter().all(|g| g.reached);
    if status.limits.is_empty() {
        return Err("Antigravity /usage: no supported quota windows in report".into());
    }
    status.source = Some(DataSource::Live);
    status.as_of = Some(Utc::now());
    Ok(())
}

fn apply_credits(status: &mut AccountStatus, value: &Value) -> Result<(), String> {
    let data = command_data(value);
    status.plan = data
        .get("plan_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let balance = data
        .get("remaining_credits")
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or("Antigravity /credits: no credit balance in report")?;
    status.credits = Some(Credits {
        has_credits: balance > 0.0,
        unlimited: false,
        balance: Some(balance.to_string()),
    });
    Ok(())
}

/// A port that was free a moment ago.
fn free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

#[cfg(test)]
mod tests;
