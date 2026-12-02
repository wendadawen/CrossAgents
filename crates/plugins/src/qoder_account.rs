//! Qoder CLI accounts: one config directory per login (`QODER_CONFIG_DIR`, always one of
//! CrossAgents' own under `<data>/accounts/`; the person's `~/.qoder` is never used). Login state, email and plan come from `qodercli status -o json`; available
//! models from `qodercli --list-models`; live quota from `get_usage_info` over stream-json;
//! token usage from session transcripts under `projects/*/*.jsonl`. Login runs `qodercli login`
//! with `NO_BROWSER=1`, which prints the browser OAuth URL to stdout and waits until auth
//! finishes.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, CoreError, DataSource, LoginCommand, ModelInfo,
    RequestUsage, SessionUsage, TokenTotals, mask_email,
};
use crossagents_drivers::claude_native::wire;
use crossagents_drivers::qoder_native;
use serde_json::Value;

use crate::account_common::{
    CliLookup, ScanEntry, blank_account_status, login_env, project_transcript_files,
    scan_cached_sessions,
};

/// Live status and quota are asked at most once a minute per account.
const LIVE_TTL: Duration = Duration::from_secs(60);

type LiveEntry = (AccountStatus, Vec<ModelInfo>);

pub struct QoderAccounts {
    command: CliLookup,
    live: crate::status_cache::ProxyAwareTtlCache<LiveEntry>,
    scanned: Mutex<HashMap<PathBuf, ScanEntry>>,
}

impl Default for QoderAccounts {
    fn default() -> Self {
        Self {
            command: CliLookup::live("qoder"),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            scanned: Mutex::default(),
        }
    }
}

impl QoderAccounts {
    #[cfg(test)]
    pub(crate) fn new(command: Option<Vec<String>>) -> Self {
        Self {
            command: CliLookup::Fixed(command),
            live: crate::status_cache::ProxyAwareTtlCache::new(LIVE_TTL),
            scanned: Mutex::default(),
        }
    }

    fn command(&self) -> Option<Vec<String>> {
        self.command.command()
    }

    /// The account's own `QODER_CONFIG_DIR`.
    fn env_for(&self, account: &Account) -> Vec<(String, String)> {
        vec![(
            "QODER_CONFIG_DIR".to_owned(),
            account.home.display().to_string(),
        )]
    }

    async fn read_status(&self, account: &Account) -> (AccountStatus, Vec<ModelInfo>) {
        let mut status = blank_account_status();
        let Some(command) = self.command() else {
            status.note = Some(
                "the Qoder CLI is not installed (npm install -g @qoder-ai/qodercli)".into(),
            );
            status.login_unknown = true;
            return (status, Vec::new());
        };
        let env = crate::proxy_env_with_base(self.env_for(account), account.proxy.as_deref(), account.egress);
        let Some(auth) = qoder_native::auth_status(&command, &env).await else {
            status.note = Some("cannot run qodercli status".into());
            status.login_unknown = true;
            return (status, Vec::new());
        };
        apply_auth_status(&mut status, &auth);
        if !status.logged_in {
            return (status, Vec::new());
        }
        // Upstream `qodercli >= 1.1.101` does not support `get_usage_info` in headless
        // stream-json mode; skip the doomed 3s probe and keep status + model discovery fast.
        status.note = Some("Qoder CLI 暂不支持读取额度".into());
        let models = match qoder_native::list_models(&command, &env).await {
            Ok(list) => list
                .into_iter()
                .map(|(id, name)| ModelInfo {
                    id,
                    name,
                    description: None,
                    context_window: None,
                    credit_multiplier: None,
                    speeds: Vec::new(),
                    // `--list-models` says only id and display name.
                    efforts: None,
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        (status, models)
    }
}

fn apply_auth_status(status: &mut AccountStatus, auth: &Value) {
    let text = |key: &str| {
        auth.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    status.logged_in = auth.get("logged_in").and_then(Value::as_bool) == Some(true);
    // An answer without the field says nothing about the login.
    status.login_unknown = auth.get("logged_in").and_then(Value::as_bool).is_none();
    status.auth_mode = text("login_method")
        .or_else(|| text("auth_source"))
        .or_else(|| text("account_type"))
        .map(str::to_owned);
    status.email = text("email").map(mask_email);
    status.plan = text("plan")
        .or_else(|| text("user_type"))
        .map(str::to_owned);
    status.source = Some(DataSource::Live);
    status.as_of = Some(Utc::now());
    if !status.logged_in {
        status.note = Some(
            text("auth_error_message")
                .or_else(|| text("auth_error_reason"))
                .unwrap_or("not logged in")
                .to_owned(),
        );
    }
}

type Reply = (Option<DateTime<Utc>>, Option<String>, Value);

fn parse_timestamp(value: Option<&Value>) -> Option<DateTime<Utc>> {
    match value {
        Some(Value::String(s)) => s.parse().ok(),
        Some(v) => v.as_i64().and_then(|n| {
            if n > 1_000_000_000_000 {
                DateTime::from_timestamp_millis(n)
            } else {
                DateTime::from_timestamp(n, 0)
            }
        }),
        None => None,
    }
}

/// Token use of one Qoder session transcript. Each assistant message may appear on multiple
/// lines; the last entry per `message.id` carries its complete usage.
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
        let at = parse_timestamp(entry.get("timestamp"));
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
            .filter(|m| !m.is_empty() && !m.starts_with('<'))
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
        let (input, cached, _cache_write) = wire::qoder_input_tokens(&usage);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input == 0 && output == 0 {
            continue;
        }
        let reasoning = usage
            .pointer("/output_tokens_details/thinking_tokens")
            .or_else(|| usage.pointer("/completion_tokens_details/reasoning_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let credits = usage.get("credits").and_then(Value::as_f64).unwrap_or(0.0);
        let call = TokenTotals {
            sessions: 0,
            input_tokens: input,
            cached_input_tokens: cached,
            output_tokens: output,
            reasoning_output_tokens: reasoning,
            credits,
        };
        totals.input_tokens += call.input_tokens;
        totals.cached_input_tokens += call.cached_input_tokens;
        totals.output_tokens += call.output_tokens;
        totals.reasoning_output_tokens += call.reasoning_output_tokens;
        totals.credits += call.credits;
        requests.push(RequestUsage {
            at: at.or(started_at).unwrap_or_default(),
            model: asked.clone().or_else(|| model.clone()),
            totals: call,
        });
    }
    if requests.is_empty() {
        return None;
    }
    requests.sort_by_key(|r| r.at);
    Some(SessionUsage {
        session_id: path.file_stem()?.to_string_lossy().into_owned(),
        started_at: started_at.unwrap_or_default(),
        model,
        originator,
        totals,
        requests,
    })
}

#[async_trait]
impl AccountProvider for QoderAccounts {
    fn name(&self) -> &str {
        "qoder"
    }

    fn default_home(&self) -> Option<PathBuf> {
        qoder_native::default_home()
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

    async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        scan_cached_sessions(
            project_transcript_files(&account.home),
            &self.scanned,
            "Qoder transcripts",
            scan_transcript,
        )
        .await
    }

    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        if !self.live.contains(account) {
            self.status(account).await;
        }
        self.live
            .get_any(account)
            .map(|(_, models)| models)
            .unwrap_or_default()
    }

    /// Runs `qodercli login` with `NO_BROWSER=1`: the CLI prints the OAuth URL to stdout
    /// (which the hub extracts for the GUI) and exits 0 once browser login finishes.
    fn login_command(&self, account: &Account) -> LoginCommand {
        let mut command = self.command().unwrap_or_else(|| vec!["qodercli".into()]);
        command.push("login".into());
        let (env, env_remove) = login_env(
            account,
            self.env_for(account)
                .into_iter()
                .chain([("NO_BROWSER".to_owned(), "1".to_owned())]),
            qoder_native::prepare_env,
        );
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

    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        self.env_for(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(home: PathBuf) -> Account {
        Account {
            id: "qoder".into(),
            provider: "qoder".into(),
            label: String::new(),
            home,
            api: None,
            egress: None,
            proxy: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn every_account_names_its_config_dir_and_login_sets_no_browser() {
        let provider = QoderAccounts::new(Some(vec!["qodercli".into()]));
        let other = account(PathBuf::from("/accounts/qoder-work"));
        assert_eq!(
            provider.agent_env(&other),
            [(
                "QODER_CONFIG_DIR".to_owned(),
                other.home.display().to_string()
            )]
        );
        let login = provider.login_command(&other);
        assert_eq!(login.command, ["qodercli", "login"]);
        assert_eq!(login.env.get("NO_BROWSER").map(String::as_str), Some("1"));
        assert_eq!(
            login.env.get("QODER_CONFIG_DIR").map(String::as_str),
            Some(other.home.display().to_string().as_str())
        );
        assert!(login.serves.is_none());
        assert!(!login.opens_browser);
    }

    #[test]
    fn auth_status_parses_signed_in_and_signed_out_json() {
        let mut status = crate::account_common::blank_account_status();
        apply_auth_status(
            &mut status,
            &json!({
                "logged_in": true,
                "version": "1.1.99",
                "auth_source": "oauth",
                "account_type": "user",
                "login_method": "browser",
                "username": "alice",
                "email": "alice@example.com",
                "user_type": "pro",
                "plan": "Pro",
            }),
        );
        assert!(status.logged_in);
        assert_eq!(status.auth_mode.as_deref(), Some("browser"));
        assert_eq!(status.email.as_deref(), Some("a***@example.com"));
        assert_eq!(status.plan.as_deref(), Some("Pro"));
        assert!(status.note.is_none());

        let mut signed_out = crate::account_common::blank_account_status();
        apply_auth_status(
            &mut signed_out,
            &json!({
                "logged_in": false,
                "version": "1.1.99",
                "auth_error_reason": "not_authenticated",
                "auth_error_message": "Please run /login",
            }),
        );
        assert!(!signed_out.logged_in);
        assert_eq!(signed_out.note.as_deref(), Some("Please run /login"));
    }

    #[tokio::test]
    async fn an_unknown_login_is_not_cached() {
        let home = tempfile::tempdir().unwrap();
        let provider = QoderAccounts::new(Some(vec!["/nonexistent/qodercli-for-test".into()]));
        let acct = account(home.path().to_path_buf());
        let status = provider.status(&acct).await;
        assert!(status.login_unknown);
        assert!(
            !provider.live.contains(&acct),
            "a failed probe must be asked again, not served for a minute"
        );
    }

    #[test]
    fn scans_transcript_deduping_replies_for_gateway_and_byok_usage() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("projects").join("C--work");
        std::fs::create_dir_all(&dir).unwrap();
        // Gateway style (input_tokens includes cached) and Anthropic BYOK style (cache > input).
        let text = [
            json!({ "type": "user", "timestamp": "2026-11-20T08:00:00Z", "entrypoint": "cli" })
                .to_string(),
            json!({ "type": "assistant", "timestamp": "2026-11-20T08:00:02Z",
                "message": { "id": "m1", "model": "auto", "usage": {
                    "input_tokens": 1000, "cache_read_input_tokens": 400, "output_tokens": 10 } } })
            .to_string(),
            json!({ "type": "assistant", "timestamp": "2026-11-20T08:00:03Z",
                "message": { "id": "m1", "model": "auto", "usage": {
                    "input_tokens": 1000, "cache_read_input_tokens": 400, "output_tokens": 25,
                    "credits": 0.5 } } })
            .to_string(),
            json!({ "type": "assistant", "timestamp": "2026-11-20T08:00:10Z",
                "message": { "id": "m2", "model": "claude-sonnet-4-5", "usage": {
                    "input_tokens": 12, "cache_read_input_tokens": 1200, "cache_creation_input_tokens": 88,
                    "output_tokens": 30, "output_tokens_details": { "thinking_tokens": 10 } } } })
            .to_string(),
        ]
        .join("\n");
        std::fs::write(dir.join("s1.jsonl"), text).unwrap();
        std::fs::write(dir.join("empty.jsonl"), "{\"type\":\"user\"}\n").unwrap();

        let usage = scan_transcript(&dir.join("s1.jsonl")).unwrap();
        assert_eq!(usage.session_id, "s1");
        assert_eq!(usage.originator.as_deref(), Some("cli"));
        assert_eq!(usage.requests.len(), 2);
        // m1: 1000 input (400 cached), 25 out; m2: 12+1200+88=1300 input (1200 cached), 30 out
        assert_eq!(usage.totals.input_tokens, 2300);
        assert_eq!(usage.totals.cached_input_tokens, 1600);
        assert_eq!(usage.totals.output_tokens, 55);
        assert_eq!(usage.totals.reasoning_output_tokens, 10);
        assert!((usage.totals.credits - 0.5).abs() < 1e-9);
        assert!(scan_transcript(&dir.join("empty.jsonl")).is_none());
    }

    #[tokio::test]
    async fn status_skips_headless_usage_probe_and_reports_unsupported_note_fast() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock-qodercli.sh");
        #[cfg(not(windows))]
        let cmd = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &script,
                r#"#!/bin/sh
if [ "$1" = "status" ]; then
  printf '{"logged_in":true,"login_method":"browser","email":"u@example.com","plan":"Pro"}\n'
  exit 0
fi
if [ "$1" = "--list-models" ]; then
  printf 'MODEL\nAuto\nUltimate\n'
  exit 0
fi
sleep 10
exit 2
"#,
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            vec![script.display().to_string()]
        };
        #[cfg(windows)]
        let cmd = {
            let ps = dir.path().join("mock-qodercli.ps1");
            std::fs::write(
                &ps,
                r#"
if ($args[0] -eq 'status') { Write-Output '{"logged_in":true,"login_method":"browser","email":"u@example.com","plan":"Pro"}'; exit 0 }
if ($args[0] -eq '--list-models') { Write-Output "MODEL`nAuto`nUltimate"; exit 0 }
Start-Sleep -Seconds 10; exit 2
"#,
            )
            .unwrap();
            vec![
                "powershell".into(),
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                ps.display().to_string(),
            ]
        };
        let provider = QoderAccounts::new(Some(cmd));
        let acct = account(dir.path().to_path_buf());
        let started = std::time::Instant::now();
        let status = provider.status(&acct).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(status.logged_in);
        assert_eq!(status.plan.as_deref(), Some("Pro"));
        assert_eq!(status.note.as_deref(), Some("Qoder CLI 暂不支持读取额度"));
        let models = provider.models(&acct).await;
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["auto", "ultimate"]
        );
    }
}
