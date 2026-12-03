use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crossagents_core::{CoreError, McpServerSpec};
use serde_json::{Map, Value, json};
use tokio::process::Command;

use crate::process::{
    apply_cli_path_with_env, apply_env_with_proxy_overrides, hide_console,
    strip_inherited_account_env, without_internal_env,
};

pub(super) struct SessionFiles {
    pub(super) dir: PathBuf,
    has_plugin: bool,
}

impl SessionFiles {
    pub(super) fn new(servers: &[McpServerSpec]) -> Result<Self, CoreError> {
        let files = Self {
            dir: std::env::temp_dir().join(format!("crossagents-cursor-{}", uuid::Uuid::new_v4())),
            has_plugin: !servers.is_empty(),
        };
        if files.has_plugin {
            files.create()?;
            // Measured 2026-11-09 on CLI 2026.11.05-86047df: a `--plugin-dir` server
            // is named `plugin-${displayName}-${mcpServers key}`. The directory was
            // `ns-dirleaf`, the manifest name `ns-manifest`, displayName `ns-display`,
            // and the server key `ns-server`; the tool server was
            // `plugin-ns-display-ns-server`. The parent path was not used. Without
            // displayName the directory name is used instead, which is why a fresh
            // `crossagents-cursor-<uuid>` directory changed the namespace every
            // session. displayName stays fixed. The directory stays per session,
            // because `mcp.json` is this session's and must not be shared.
            let manifest = json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": "crossagents",
                "displayName": "crossagents"
            });
            let mut entries = Map::new();
            for server in servers {
                entries.insert(
                    server.name.clone(),
                    json!({"command":server.command,"args":server.args,"env":server.env}),
                );
            }
            for (name, content) in [
                ("plugin.json", manifest),
                ("mcp.json", json!({"mcpServers":entries})),
            ] {
                files
                    .write(name, content.to_string().as_bytes())
                    .map_err(|e| CoreError::Agent(format!("cannot write Cursor {name}: {e}")))?;
            }
        }
        Ok(files)
    }

    fn create(&self) -> Result<(), CoreError> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&self.dir)
            .map_err(|e| CoreError::Agent(format!("cannot create {}: {e}", self.dir.display())))
    }

    fn write(&self, name: &str, content: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(self.dir.join(name))?.write_all(content)
    }

    pub(super) fn plugin(&self) -> Option<&Path> {
        self.has_plugin.then_some(self.dir.as_path())
    }

    pub(super) fn message(&self, text: &str) -> Result<String, CoreError> {
        self.create()?;
        let name = format!("message-{}.md", uuid::Uuid::new_v4());
        let path = self.dir.join(&name);
        self.write(&name, text.as_bytes())
            .map_err(|e| CoreError::Agent(format!("cannot write {}: {e}", path.display())))?;
        Ok(format!(
            "The message is in the file {}. Read all of it and treat it as the message itself.",
            path.display()
        ))
    }

    pub(super) fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for SessionFiles {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Token counts parsed from the terminal `result` event's `usage` object. The
/// installed CLIs emit camelCase field names; snake_case spellings are accepted
/// for compatibility. Missing/renamed, non-numeric, and negative values become 0.
#[derive(Default)]
pub(super) struct ResultUsage {
    pub(super) input_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) cache_read_tokens: u64,
    pub(super) cache_write_tokens: u64,
    pub(super) reasoning_tokens: u64,
}

impl ResultUsage {
    pub(super) fn from_value(raw: &Value) -> Self {
        let num = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| raw.get(*key))
                .and_then(parse_token)
                .unwrap_or(0)
        };
        Self {
            input_tokens: num(&["inputTokens", "input_tokens"]),
            output_tokens: num(&["outputTokens", "output_tokens"]),
            cache_read_tokens: num(&["cacheReadTokens", "cache_read_tokens"]),
            cache_write_tokens: num(&["cacheWriteTokens", "cache_write_tokens"]),
            // Observed as `reasoningTokens`; `reasoning_output_tokens` is the
            // snake_case name of the `TokenUsage` field it feeds.
            reasoning_tokens: num(&["reasoningTokens", "reasoning_output_tokens"]),
        }
    }
}

fn parse_token(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n.is_finite() && n >= 0.0 && n.fract() == 0.0).then_some(n as u64)
}

/// A Cursor CLI child for `program args` in `cwd`, started the way every vendor CLI is: the
/// hub-internal egress entry withheld, inherited cross-vendor account variables
/// (`ANTHROPIC_*`, `OPENAI_*`, etc.) not inherited while machine-login `CURSOR_*`
/// stays intact, empty proxy values removing the inherited proxy, SOCKS5 and authenticated
/// proxies rewritten to the local gateway, `PATH` augmented, no console window. Stdio and
/// `kill_on_drop` stay with the caller.
pub(super) async fn cli_command(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> Result<Command, CoreError> {
    let mut process_env = without_internal_env(env);
    crate::socks5_bridge::rewrite_proxy_env(&mut process_env).await?;
    let mut cmd = Command::new(program);
    strip_inherited_account_env(&mut cmd);
    cmd.args(args).current_dir(cwd);
    apply_env_with_proxy_overrides(&mut cmd, &process_env);
    apply_cli_path_with_env(&mut cmd, program, &process_env);
    hide_console(&mut cmd);
    Ok(cmd)
}

/// Each model's context window as the CLI's own list states it: `--list-models` prints
/// `slug - Display Name`, and some display names carry the window (`Claude Opus 5 1M
/// Thinking`). Empty when the CLI cannot list; models whose names say nothing are absent.
pub(super) async fn fetch_windows(
    command: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> std::collections::HashMap<String, u64> {
    let Some((program, args)) = crate::argv::launch_command(command, vec!["--list-models".into()])
    else {
        return Default::default();
    };
    let Ok(mut cmd) = cli_command(&program, &args, cwd, env).await else {
        return Default::default();
    };
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match crate::process::output_with_timeout(&mut cmd, Duration::from_secs(10)).await {
        Ok(out) if out.status.success() => {
            parse_model_windows(&String::from_utf8_lossy(&out.stdout))
        }
        _ => Default::default(),
    }
}

/// `slug - Display Name` lines to `slug -> window` for the names that state one.
pub(super) fn parse_model_windows(list: &str) -> std::collections::HashMap<String, u64> {
    list.lines()
        .filter_map(|line| {
            let (slug, name) = line.split_once(" - ")?;
            Some((slug.trim().to_owned(), window_in_name(name)?))
        })
        .collect()
}

/// The window a display name states as a word of its own: `1M` is 1_000_000, `200K` 200_000.
fn window_in_name(name: &str) -> Option<u64> {
    name.split_whitespace().find_map(|word| {
        let unit = match word.chars().last()?.to_ascii_uppercase() {
            'M' => 1_000_000.0,
            'K' => 1_000.0,
            _ => return None,
        };
        let n: f64 = word[..word.len() - 1].parse().ok()?;
        (n.is_finite() && n > 0.0).then(|| (n * unit).round() as u64)
    })
}
