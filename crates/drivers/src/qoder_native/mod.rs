//! `qoder-native`: Qoder CLI (`qodercli`) over its stream-json control protocol
//!
//! Qoder CLI speaks the full Claude Code / Agent SDK stream-json control protocol
//! (`initialize`, `can_use_tool`, `interrupt`, `set_model`, `apply_flag_settings`,
//! `get_context_usage`, `get_usage_info`, `--strict-mcp-config`,
//! `--permission-prompt-tool stdio`, `--replay-user-messages`, `--resume`,
//! `--fork-session`, `--resume-session-at`). Sessions therefore run on
//! [`crate::claude_native`] with [`Flavor::Qoder`]; this module adds Qoder's CLI lookup,
//! `qodercli --list-models` discovery, `qodercli status -o json` / `get_usage_info`
//! account probes, environment isolation, and cross-directory transcript adoption.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    Capabilities, CliStatus, CoreError, Driver, DriverKind, DriverSession, SessionSpec,
};
use serde_json::Value;

use crate::claude_native::ClaudeNativeDriver;
use crate::claude_native::dialect::{
    StreamJsonHooks, adopt_project_transcript, check_cli_available, prepare_flavor_command,
    prepare_flavor_env, withheld_env_for,
};
use crate::claude_native::wire::Flavor;
use crate::locate::Cli;

/// How long `qodercli status -o json` and `qodercli --list-models` may take.
const QUERY_TIMEOUT: Duration = Duration::from_secs(12);

struct QoderHooks;

impl StreamJsonHooks for QoderHooks {
    fn adopt_transcript(&self, session_id: &str, cwd: &Path, env: &[(String, String)]) {
        adopt_transcript(session_id, cwd, env);
    }

    fn prepare_env(&self, env: &mut Vec<(String, String)>) -> Vec<String> {
        prepare_env(env)
    }
}

/// Built-in Qoder model preset keys (`qodercli --list-models` prints their display names).
const PRESETS: [(&str, &str); 5] = [
    ("auto", "Auto"),
    ("ultimate", "Ultimate"),
    ("performance", "Performance"),
    ("efficient", "Efficient"),
    ("lite", "Lite"),
];

/// Auth env vars whose empty value means "unset / use saved login" rather than an explicit key.
const AUTH_ENV_VARS: [&str; 4] = [
    "QODER_PERSONAL_ACCESS_TOKEN",
    "QODER_SERVICE_ACCOUNT_KEY",
    "QODERCN_SERVICE_ACCOUNT_KEY",
    "QODER_SDK_ACCESS_TOKEN",
];

/// The `qoder-native` driver for one Profile.
pub struct QoderNativeDriver {
    inner: ClaudeNativeDriver,
    /// Models explicitly pinned by configuration: skip replacing with `--list-models`.
    pinned: bool,
    /// Model ids discovered for `qodercli`.
    discovered_models: Mutex<Option<Vec<String>>>,
    /// What to say when a session is asked of a CLI this machine does not have.
    missing: Option<String>,
}

impl QoderNativeDriver {
    /// `cli` is the description's CLI: `QODER_CLI` when set, else `qodercli` on `PATH` or
    /// its native install location (`~/.qoder/bin/qodercli/qodercli.exe` on Windows,
    /// `~/.local/bin/qodercli` on macOS/Linux).
    pub fn new(name: impl Into<String>, cli: Cli, models: Vec<String>) -> Self {
        let name = name.into();
        let missing = cli.missing_message(&name);
        Self {
            inner: ClaudeNativeDriver::with_dialect(
                name,
                cli,
                models,
                Flavor::Qoder,
                Arc::new(QoderHooks),
            ),
            pinned: false,
            discovered_models: Mutex::new(None),
            missing,
        }
    }

    /// Keep the configured `models` list rather than replacing it with `--list-models`.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    fn check(&self, spec: &SessionSpec) -> Result<(), CoreError> {
        check_cli_available(&self.inner, self.missing.as_deref(), spec)
    }
}

#[async_trait]
impl Driver for QoderNativeDriver {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn kind(&self) -> DriverKind {
        DriverKind::QoderNative
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn models(&self) -> Vec<String> {
        if !self.pinned
            && let Some(models) = self
                .discovered_models
                .lock()
                .expect("discovered_models lock")
                .as_ref()
            && !models.is_empty()
        {
            return models.clone();
        }
        self.inner.models()
    }

    fn installed(&self) -> bool {
        self.inner.installed()
    }

    async fn cli_status(&self) -> Option<CliStatus> {
        Some(self.inner.status().await)
    }

    /// Asked at hub startup, in the background: local `--version` only (model queries run
    /// through the account provider with per-account proxy enforcement).
    async fn probe_cli(&self) {
        self.inner.probe_cli().await;
    }

    /// Forward every default-implemented method so takeover, refresh, and lookup reports work.
    fn refresh_cli(&self) {
        self.inner.refresh_cli();
        *self
            .discovered_models
            .lock()
            .expect("discovered_models lock") = None;
    }

    fn cli_places(&self) -> Vec<String> {
        self.inner.cli_places()
    }

    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
        self.check(&spec)?;
        self.inner.open(spec).await
    }

    async fn resume(
        &self,
        session_id: &str,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        self.check(&spec)?;
        self.inner.resume(session_id, spec).await
    }

    async fn adopt(
        &self,
        session_id: &str,
        turn_running: bool,
        spec: SessionSpec,
    ) -> Result<Option<Box<dyn DriverSession>>, CoreError> {
        self.inner.adopt(session_id, turn_running, spec).await
    }
}

/// Makes session `session_id` resumable from `cwd`. Qoder stores transcripts under
/// `<QODER_CONFIG_DIR>/projects/<project_folder(cwd)>/<session_id>.jsonl`, so resuming or
/// forking into another working directory (such as a run worktree) may not find a transcript
/// written in the original directory. Copy it into the new directory's folder when absent.
pub(crate) fn adopt_transcript(session_id: &str, cwd: &Path, env: &[(String, String)]) {
    adopt_project_transcript(
        home(env).map(|home| home.join("projects")),
        project_folder(cwd),
        session_id,
        "Qoder",
    );
}

/// Qoder's config directory for a session with environment `env`: its `QODER_CONFIG_DIR`.
/// `None` without one: the person's own `~/.qoder` is never read or written.
fn home(env: &[(String, String)]) -> Option<PathBuf> {
    env.iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("QODER_CONFIG_DIR"))
        .map(|(_, v)| PathBuf::from(v))
        .filter(|v| !v.as_os_str().is_empty())
}

/// `~/.qoder`: where `qodercli` keeps its settings and transcripts when nothing moves it. It
/// is the person's own: CrossAgents never reads or writes it, and uses this path only to
/// refuse an account that would sit on it.
pub fn default_home() -> Option<PathBuf> {
    let user = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(user).join(".qoder"))
}

/// The inherited variables a Qoder process is started without (see [`Flavor::withholds`]).
pub fn withheld_env() -> Vec<String> {
    withheld_env_for(Flavor::Qoder)
}

/// Prepare a Qoder child's environment: withhold enclosing `QODER_*` session variables and
/// convert empty credential overrides into `env_remove` so saved logins win cleanly.
pub fn prepare_env(env: &mut Vec<(String, String)>) -> Vec<String> {
    prepare_flavor_env(Flavor::Qoder, &AUTH_ENV_VARS, env)
}

/// The folder name `qodercli` uses under `projects/` for `cwd`: matches `tf(cwd)` in
/// `@qoder-ai/qodercli` 1.1.99 — every non-ASCII-alphanumeric character becomes `-`, and
/// names longer than 200 characters are truncated to 200 plus `-{djb2_base36}`.
pub(crate) fn project_folder(cwd: &Path) -> String {
    let raw = cwd.display().to_string();
    let path = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let sanitized: String = path
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if sanitized.chars().count() <= 200 {
        return sanitized;
    }
    let prefix: String = sanitized.chars().take(200).collect();
    let mut hash: i32 = 5381;
    for unit in path.encode_utf16() {
        hash = hash.wrapping_mul(33) ^ (unit as i32);
    }
    let abs = (hash as i64).unsigned_abs();
    format!("{prefix}-{}", base36(abs))
}

fn base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize] as char);
        n /= 36;
    }
    out.into_iter().rev().collect()
}

/// Runs `qodercli status -o json` for an account's environment. `None` when `qodercli`
/// cannot run or prints non-JSON output.
pub async fn auth_status(command: &[String], env: &[(String, String)]) -> Option<Value> {
    let mut cmd = prepare_flavor_command(
        Flavor::Qoder,
        &AUTH_ENV_VARS,
        command,
        env,
        false,
        "empty qodercli launch command",
    )
    .await
    .ok()?;
    cmd.args(["status", "-o", "json"]);
    let output = crate::process::output_with_timeout(&mut cmd, QUERY_TIMEOUT)
        .await
        .ok()?;
    serde_json::from_slice(&output.stdout).ok()
}

/// Runs `qodercli --list-models` and parses `(model_id, display_name)` pairs.
pub async fn list_models(
    command: &[String],
    env: &[(String, String)],
) -> Result<Vec<(String, String)>, CoreError> {
    let program = command.first().map(String::as_str).unwrap_or_default();
    let mut cmd = prepare_flavor_command(
        Flavor::Qoder,
        &AUTH_ENV_VARS,
        command,
        env,
        false,
        "empty qodercli launch command",
    )
    .await?;
    cmd.arg("--list-models").stderr(Stdio::piped());
    let output = match crate::process::output_with_timeout(&mut cmd, QUERY_TIMEOUT).await {
        Ok(output) => output,
        Err(crate::process::TimedOutputError::TimedOut) => {
            return Err(CoreError::Agent("qodercli --list-models timed out".into()));
        }
        Err(crate::process::TimedOutputError::Io(e)) => {
            return Err(CoreError::Agent(format!("cannot run {program}: {e}")));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(CoreError::Agent(if detail.is_empty() {
            format!("qodercli --list-models exited with {}", output.status)
        } else {
            detail
        }));
    }
    Ok(parse_models(&String::from_utf8_lossy(&output.stdout)))
}

/// Parses `qodercli --list-models` output (`MODEL\n<displayName>\n<displayName> (<key>)\n...`)
/// into deduplicated `(id, display_name)` pairs.
pub fn parse_models(text: &str) -> Vec<(String, String)> {
    let clean = strip_ansi(text);
    let mut out: Vec<(String, String)> = Vec::new();
    for raw in clean.lines() {
        let line = raw.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("MODEL") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("not logged in")
            || lower.starts_with("failed to ")
            || lower.starts_with("no models ")
            || lower.starts_with("warning:")
        {
            continue;
        }
        let (id, name) = if let Some((prefix, rest)) = line.rsplit_once(" (")
            && let Some(key) = rest.strip_suffix(')')
            && !key.is_empty()
            && !key.contains('…')
        {
            let name = prefix.trim();
            (
                key.trim().to_owned(),
                if name.is_empty() {
                    key.trim().to_owned()
                } else {
                    name.to_owned()
                },
            )
        } else if let Some((preset_id, preset_name)) = PRESETS
            .iter()
            .find(|(id, name)| line.eq_ignore_ascii_case(id) || line.eq_ignore_ascii_case(name))
        {
            ((*preset_id).to_owned(), (*preset_name).to_owned())
        } else if !line.contains(char::is_whitespace) {
            (line.to_owned(), line.to_owned())
        } else {
            continue;
        };
        if !id.is_empty() && !out.iter().any(|(seen, _)| seen == &id) {
            out.push((id, name));
        }
    }
    out
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Upstream `qodercli >= 1.1.101` does not support `get_usage_info` in headless
/// `-p --input-format stream-json` mode, so skip spawning a doomed 3s probe and return
/// immediately.
pub async fn probe_usage(_command: &[String], _env: &[(String, String)]) -> Result<Value, CoreError> {
    Err(CoreError::Agent("Qoder CLI 暂不支持读取额度".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_auth_overrides_remove_credentials_instead_of_setting_empty_values() {
        let mut env = vec![
            ("QODER_PERSONAL_ACCESS_TOKEN".into(), String::new()),
            ("qoder_sdk_access_token".into(), String::new()),
            ("QODER_CONFIG_DIR".into(), "/private/qoder".into()),
            ("OTHER_EMPTY".into(), String::new()),
        ];
        let remove = prepare_env(&mut env);
        let mut command = std::process::Command::new("unused");
        command.env("QODER_PERSONAL_ACCESS_TOKEN", "parent-pat");
        command.env("qoder_sdk_access_token", "parent-sdk");
        for key in remove {
            command.env_remove(key);
        }
        command.envs(env);
        let overrides: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        for key in ["QODER_PERSONAL_ACCESS_TOKEN", "qoder_sdk_access_token"] {
            assert_eq!(overrides.get(std::ffi::OsStr::new(key)), Some(&None));
        }
        assert_eq!(
            overrides[std::ffi::OsStr::new("QODER_CONFIG_DIR")],
            Some(std::ffi::OsStr::new("/private/qoder"))
        );
        assert_eq!(
            overrides[std::ffi::OsStr::new("OTHER_EMPTY")],
            Some(std::ffi::OsStr::new(""))
        );
    }

    #[test]
    fn explicit_qoder_credentials_are_preserved() {
        let mut env = vec![
            ("QODER_PERSONAL_ACCESS_TOKEN".into(), "pat-123".into()),
            ("QODER_REGION".into(), "cn".into()),
        ];
        let original = env.clone();
        let remove = prepare_env(&mut env);
        assert_eq!(env, original);
        for key in ["QODER_PERSONAL_ACCESS_TOKEN", "QODER_REGION"] {
            assert!(
                !remove
                    .iter()
                    .any(|removed| removed.eq_ignore_ascii_case(key))
            );
        }
    }

    #[test]
    fn runs_on_the_qoder_driver_and_exposes_capabilities() {
        let driver = QoderNativeDriver::new(
            "qoder",
            Cli::at(vec!["my-qodercli".into()]),
            vec!["auto".into(), "ultimate".into()],
        );
        assert_eq!(driver.kind(), DriverKind::QoderNative);
        assert_eq!(driver.name(), "qoder");
        assert_eq!(driver.models(), ["auto", "ultimate"]);
        let caps = driver.capabilities();
        assert!(
            caps.streaming
                && caps.interrupt
                && caps.mcp
                && caps.resume
                && caps.move_cwd
                && caps.fork
                && caps.set_model
                && caps.usage
                && caps.rate_limits
                && caps.permission_callback
                && caps.compaction
        );
        assert!(!caps.steer);
    }

    #[test]
    fn project_folder_matches_qoder_tf_algorithm() {
        assert_eq!(
            project_folder(Path::new(r"C:\Users\Link\Dev\CrossAgents")),
            "C--Users-Link-Dev-CrossAgents"
        );
        assert_eq!(
            project_folder(Path::new("/home/me/my_repo.v2")),
            "-home-me-my-repo-v2"
        );
        // Long path (> 200 chars) truncates to 200 + `-{djb2_base36}`.
        let long = format!("/{}", "a".repeat(250));
        let folder = project_folder(Path::new(&long));
        assert!(folder.starts_with(&format!("-{}", "a".repeat(199))));
        let (prefix, suffix) = folder.rsplit_once('-').unwrap();
        assert_eq!(prefix.len(), 200);
        assert!(!suffix.is_empty());
        assert!(suffix.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn adopt_transcript_copies_session_across_directories() {
        let home = tempfile::tempdir().unwrap();
        let env = [(
            "QODER_CONFIG_DIR".to_owned(),
            home.path().display().to_string(),
        )];
        let old = home.path().join("projects").join("C--old-repo");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("s1.jsonl"), "{\"type\":\"user\"}\n").unwrap();
        let cwd = Path::new(r"C:\work\wt-1");
        adopt_transcript("s1", cwd, &env);
        let adopted = home.path().join("projects").join(project_folder(cwd));
        assert_eq!(
            std::fs::read_to_string(adopted.join("s1.jsonl")).unwrap(),
            "{\"type\":\"user\"}\n"
        );
        adopt_transcript("missing", cwd, &env);
        assert!(!adopted.join("missing.jsonl").exists());
    }

    #[test]
    fn parses_list_models_presets_and_custom_models() {
        let output = "\x1b[1mMODEL\x1b[0m\n\
            Auto\n\
            Ultimate\n\
            Performance\n\
            Efficient\n\
            Lite\n\
            Claude Sonnet 4.5 (claude-sonnet-4-5)\n\
            qwen3-coder-plus\n\
            Auto\n";
        let parsed = parse_models(output);
        assert_eq!(
            parsed,
            vec![
                ("auto".into(), "Auto".into()),
                ("ultimate".into(), "Ultimate".into()),
                ("performance".into(), "Performance".into()),
                ("efficient".into(), "Efficient".into()),
                ("lite".into(), "Lite".into()),
                ("claude-sonnet-4-5".into(), "Claude Sonnet 4.5".into()),
                ("qwen3-coder-plus".into(), "qwen3-coder-plus".into()),
            ]
        );
        assert!(parse_models("Not logged in. Run `qodercli login` to authenticate.\n").is_empty());
    }

    #[tokio::test]
    async fn mock_qoder_session_round_trips_protocol_env_usage_context_and_model_switch() {
        // Skip only if `node` is unavailable in the test environment.
        if std::process::Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock-qodercli.mjs");
        std::fs::write(
            &script,
            r#"
import readline from 'node:readline';
const argv = process.argv.slice(2);
if (argv.includes('--verbose')) {
  console.error('unexpected --verbose');
  process.exit(2);
}
if (process.env.QODER_EXPOSE_TOKEN_USAGE !== '1') {
  console.error('missing QODER_EXPOSE_TOKEN_USAGE=1');
  process.exit(3);
}
const rl = readline.createInterface({ input: process.stdin });
const send = (obj) => process.stdout.write(JSON.stringify(obj) + '\n');
let lastSetModel = null;
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.type === 'control_request') {
    const { request_id: id, request: req } = msg;
    if (req.subtype === 'initialize') {
      send({ type: 'control_response', response: { subtype: 'success', request_id: id, response: { commands: [], skills: [] } } });
      send({ type: 'system', subtype: 'init', session_id: 's1', slash_commands: ['compact'], skills: ['review'] });
    } else if (req.subtype === 'set_model') {
      lastSetModel = req;
      send({ type: 'control_response', response: { subtype: 'success', request_id: id, response: { ok: true } } });
    } else if (req.subtype === 'apply_flag_settings') {
      send({ type: 'control_response', response: { subtype: 'success', request_id: id, response: { applied: { effort: req.settings?.model?.reasoningEffort ?? null } } } });
    } else if (req.subtype === 'get_usage_info') {
      send({
        type: 'control_response',
        response: {
          subtype: 'success',
          request_id: id,
          response: {
            usage: {
              userId: 'u1',
              userType: 'pro',
              totalUsagePercentage: 25,
              expiresAt: 1793084400,
              isQuotaExceeded: false,
              usageType: 'credits',
              userQuota: { total: 1000, used: 250, remaining: 750, percentage: 25, unit: 'credits' }
            },
            session: { total_credits: 0.5, model_usage: {} }
          }
        }
      });
    } else if (req.subtype === 'get_context_usage') {
      send({
        type: 'control_response',
        response: {
          subtype: 'success',
          request_id: id,
          response: {
            model: lastSetModel?.model ?? 'auto',
            contextWindow: { usedPercentage: 5.0 },
            categories: [
              { type: 'system_prompt', percentage: 2.0 },
              { type: 'messages', percentage: 3.0 },
              { type: 'free_space', percentage: 95.0 }
            ]
          }
        }
      });
    } else if (req.subtype === 'interrupt') {
      send({ type: 'control_response', response: { subtype: 'success', request_id: id, response: { still_queued: [] } } });
    }
  } else if (msg.type === 'user') {
    send({ type: 'stream_event', parent_tool_use_id: null, event: { type: 'message_start', message: { id: 'm1', usage: { input_tokens: 10000, context_usage_ratio: 0.05 } } } });
    send({ type: 'stream_event', parent_tool_use_id: null, event: { type: 'content_block_delta', delta: { type: 'text_delta', text: 'hello from qoder' } } });
    send({ type: 'stream_event', parent_tool_use_id: null, event: { type: 'message_delta', usage: { input_tokens: 10000, cache_read_input_tokens: 4000, output_tokens: 20, context_usage_ratio: 0.05 } } });
    send({
      type: 'result',
      subtype: 'success',
      is_error: false,
      result: 'hello from qoder',
      usage: { input_tokens: 10000, cache_read_input_tokens: 4000, cache_creation_input_tokens: 0, output_tokens: 20, context_usage_ratio: 0.05 },
      modelUsage: { auto: { contextWindow: 0 } }
    });
  }
});
"#,
        )
        .unwrap();

        let driver = QoderNativeDriver::new(
            "qoder",
            Cli::at(vec!["node".into(), script.display().to_string()]),
            vec!["auto".into()],
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let spec = SessionSpec {
            agent: crossagents_core::Agent {
                id: crossagents_core::AgentId::new(),
                name_source: crossagents_core::NameSource::Chosen,
                topic: None,
                archived_at: None,
                home: PathBuf::new(),
                name: "qoder-test".into(),
                plugin: "qoder".into(),
                driver: Some("qoder-native".into()),
                model: Some("auto".into()),
                cwd: dir.path().to_path_buf(),
                config: json!({ "effort": "high", "permission_mode": "acceptEdits" }),
                status: crossagents_core::AgentStatus::Stopped,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            },
            mcp_servers: vec![],
            permission: crossagents_core::PermissionPolicy::Bypass,
            permissions: None,
            command: None,
            instructions: None,
            env: vec![
                ("QODER_CONFIG_DIR".into(), dir.path().display().to_string()),
                ("HTTP_PROXY".into(), String::new()),
                ("HTTPS_PROXY".into(), String::new()),
                ("ALL_PROXY".into(), String::new()),
            ],
            events: tx,
            context_windows: Default::default(),
        };
        let session = driver.open(spec).await.unwrap();
        let outcome = session.prompt("hi").await.unwrap();
        assert_eq!(outcome.stop_reason, crossagents_core::StopReason::EndTurn);
        session.set_model(Some("ultimate"), Some("xhigh")).await.unwrap();
        session.set_model(None, Some("low")).await.unwrap();
        session.shutdown().await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev.kind);
        }
        assert!(events.iter().any(|k| matches!(
            k,
            crossagents_core::SessionEventKind::Output { stream: crossagents_core::OutputStream::Text, text } if text == "hello from qoder"
        )));
        assert!(events.iter().any(|k| matches!(
            k,
            crossagents_core::SessionEventKind::Usage { used: 10_020, size: 200_000, tokens: Some(t), .. }
                if t.input == 10_000 && t.cached_input == 4_000 && t.output == 20
        )), "{events:?}");
        assert!(events.iter().any(|k| matches!(
            k,
            crossagents_core::SessionEventKind::ContextBreakdown { parts }
                if parts.len() == 3 && parts[0].id == "system_prompt" && parts[0].tokens == 4_000
        )), "{events:?}");
        assert!(events.iter().any(|k| matches!(
            k,
            crossagents_core::SessionEventKind::RateLimits { limits }
                if limits.plan.as_deref() == Some("pro") && limits.windows.len() == 1
        )), "{events:?}");
    }
}
