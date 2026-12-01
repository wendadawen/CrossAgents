//! Dialect capabilities and extension hooks for stream-json CLI flavors.
//!
//! Keeps [`crate::claude_native`] independent of sibling stream-json driver modules:
//! sibling drivers supply their own [`StreamJsonHooks`] implementation when constructing a
//! driver via [`super::ClaudeNativeDriver::with_dialect`].

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crossagents_core::{CoreError, Driver, EgressPolicy, SessionSpec};
use tokio::process::Command;

use super::ClaudeNativeDriver;
use super::wire::{Flavor, Start};
use crate::process::{
    apply_cli_path_with_env, apply_env_with_proxy_overrides, check_proxy, hide_console,
    system_proxy_env_for, without_internal_env,
};

/// Default handshake timeout for stream-json `initialize`.
pub(super) const INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// `qodercli >= 1.1.101` silently ignores `control_request` (`initialize`) in headless
/// `-p --input-format stream-json`, so probe briefly before falling back to no-control mode.
const QODER_INIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Declarative protocol & launch capabilities for a stream-json CLI [`Flavor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectCaps {
    /// Whether messages written mid-turn are read before the turn finishes.
    pub steer: bool,
    /// Whether `get_context_usage` control requests are supported.
    pub supports_context_usage: bool,
    /// Whether resuming a session replays historical messages followed by a closing `result`.
    pub replays_on_resume: bool,
    /// Handshake timeout waiting for the `initialize` control response.
    pub init_timeout: Duration,
    /// Whether a silent `initialize` timeout with a live child enters no-control mode.
    pub tolerate_silent_init: bool,
    /// Whether `set_model` accepts combined `model` + `reasoning_effort` fields.
    pub combined_set_model_effort: bool,
    /// Whether rate-limit polling uses Qoder's `get_usage_info` control subtype.
    pub qoder_usage_protocol: bool,
    /// Whether `QODER_EXPOSE_TOKEN_USAGE=1` is needed to surface token counts.
    pub expose_qoder_token_usage: bool,
    /// Whether Claude-compatible `CLAUDE_CODE_*` checkpoint/entrypoint variables apply.
    pub use_claude_checkpoint_env: bool,
}

impl Flavor {
    /// Returns the static capability matrix for this stream-json flavor.
    pub fn caps(self) -> DialectCaps {
        match self {
            Self::Claude => DialectCaps {
                steer: true,
                supports_context_usage: true,
                replays_on_resume: false,
                init_timeout: INIT_TIMEOUT,
                tolerate_silent_init: false,
                combined_set_model_effort: false,
                qoder_usage_protocol: false,
                expose_qoder_token_usage: false,
                use_claude_checkpoint_env: true,
            },
            Self::Codebuddy => DialectCaps {
                steer: false,
                supports_context_usage: false,
                replays_on_resume: true,
                init_timeout: INIT_TIMEOUT,
                tolerate_silent_init: false,
                combined_set_model_effort: false,
                qoder_usage_protocol: false,
                expose_qoder_token_usage: false,
                use_claude_checkpoint_env: true,
            },
            Self::Qoder => DialectCaps {
                steer: false,
                supports_context_usage: true,
                replays_on_resume: false,
                init_timeout: QODER_INIT_TIMEOUT,
                tolerate_silent_init: true,
                combined_set_model_effort: true,
                qoder_usage_protocol: true,
                expose_qoder_token_usage: true,
                use_claude_checkpoint_env: false,
            },
        }
    }
}

/// Dialect-specific lifecycle hooks injected by sibling stream-json drivers.
pub trait StreamJsonHooks: Send + Sync {
    /// Copies or prepares an existing session transcript before resuming or forking into `cwd`.
    fn adopt_transcript(&self, _session_id: &str, _cwd: &Path, _env: &[(String, String)]) {}

    /// Strips enclosing/empty vendor auth variables and returns env names to remove on spawn.
    fn prepare_env(&self, _env: &mut Vec<(String, String)>) -> Vec<String> {
        Vec::new()
    }

    /// Performs a manual transcript fork when `--fork-session` cannot honor our chosen `id`.
    /// Returning `Ok(Some(start))` overrides the default `Start::Fork`.
    fn fork_transcript(
        &self,
        _from: &str,
        _id: &str,
        _at: Option<&str>,
        _cwd: &Path,
        _env: &[(String, String)],
    ) -> Result<Option<Start>, CoreError> {
        Ok(None)
    }
}

/// Default no-op hooks for upstream Claude Code (`Flavor::Claude`).
pub struct ClaudeHooks;

impl StreamJsonHooks for ClaudeHooks {}

/// Ensures either an explicit command override was supplied or the local CLI was discovered.
pub(crate) fn check_cli_available(
    inner: &ClaudeNativeDriver,
    missing: Option<&str>,
    spec: &SessionSpec,
) -> Result<(), CoreError> {
    if spec.command.is_none() && !inner.installed() {
        let message = missing
            .map(str::to_owned)
            .unwrap_or_else(|| format!("the {} CLI is not installed", inner.name()));
        return Err(CoreError::Agent(message));
    }
    Ok(())
}

/// Lists inherited environment variable names that `flavor` withholds from child processes.
pub(crate) fn withheld_env_for(flavor: Flavor) -> Vec<String> {
    std::env::vars_os()
        .map(|(key, _)| key.to_string_lossy().into_owned())
        .filter(|key| flavor.withholds(key))
        .collect()
}

/// Withholds enclosing `flavor` variables and converts empty `auth_env_vars` overrides into
/// `env_remove` entries so saved CLI logins win cleanly.
pub(crate) fn prepare_flavor_env(
    flavor: Flavor,
    auth_env_vars: &[&str],
    env: &mut Vec<(String, String)>,
) -> Vec<String> {
    let mut remove = withheld_env_for(flavor);
    env.retain(|(key, value)| {
        let empty_auth = value.is_empty()
            && auth_env_vars
                .iter()
                .any(|auth| key.eq_ignore_ascii_case(auth));
        if empty_auth {
            remove.push(key.clone());
        }
        !empty_auth
    });
    remove
}

/// Finds `<projects>/<any folder>/<session_id>.jsonl`.
pub(crate) fn find_project_transcript(projects: &Path, session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// Copies a session transcript into `<projects>/<target_folder>/<session_id>.jsonl` when absent.
pub(crate) fn adopt_project_transcript(
    projects: Option<PathBuf>,
    target_folder: String,
    session_id: &str,
    label: &str,
) {
    let Some(projects) = projects else {
        return;
    };
    let target = projects
        .join(target_folder)
        .join(format!("{session_id}.jsonl"));
    if target.is_file() {
        return;
    }
    let Some(source) = find_project_transcript(&projects, session_id) else {
        return;
    };
    let copied = target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(&source, &target));
    if let Err(err) = copied {
        tracing::warn!(
            "cannot copy {label} session {session_id} to {}: {err}",
            target.display()
        );
    }
}

/// Builds a child [`Command`] for a stream-json flavor probe/query, applying proxy checks
/// (when `verify_api_proxy` is true), SOCKS5 bridge rewriting, env withholding, and `PATH`.
pub(crate) async fn prepare_flavor_command(
    flavor: Flavor,
    auth_env_vars: &[&str],
    command: &[String],
    env: &[(String, String)],
    verify_api_proxy: bool,
    empty_label: &str,
) -> Result<Command, CoreError> {
    let (program, extra) = command
        .split_first()
        .ok_or_else(|| CoreError::Agent(empty_label.to_owned()))?;
    let mut process_env = system_proxy_env_for(env);
    process_env.extend(without_internal_env(env));
    if verify_api_proxy {
        let api_host = flavor.api_host(env);
        let egress = EgressPolicy::from_env(env)
            .unwrap_or_else(|| EgressPolicy::default_for_provider(flavor.program()));
        let direct = check_proxy(env, Some(&api_host), egress).await?;
        process_env.extend(direct);
    }
    crate::socks5_bridge::rewrite_proxy_env(&mut process_env).await?;
    let remove = prepare_flavor_env(flavor, auth_env_vars, &mut process_env);
    let mut cmd = Command::new(program);
    for key in remove {
        cmd.env_remove(key);
    }
    cmd.args(extra);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    apply_env_with_proxy_overrides(&mut cmd, &process_env);
    apply_cli_path_with_env(&mut cmd, Path::new(program), &process_env);
    cmd.current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    hide_console(&mut cmd);
    Ok(cmd)
}
