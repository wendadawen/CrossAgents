//! `antigravity-native`: Google Antigravity CLI's headless stream-json
//!
//! One process per session: `agy --input-format stream-json --output-format stream-json`
//! stays up and takes one `user` message per turn on stdin, answering in NDJSON. That is
//! cheaper than restarting it per turn, and the process holds the conversation; when it is
//! gone (an interrupt, a crash), the next turn starts a new one with
//! `--conversation <id>`, which is also what [`Driver::resume`] does.
//! Image turns use `agy acp` with the same conversation id because headless input
//! supports only text blocks.
//!
//! - The conversation id is the CLI's: it arrives in `init`/`result`, and the session
//!   reports it as [`SessionEventKind::Started`] once it has it. A new session therefore
//!   has a provisional id until its first turn.
//! - Headless mode has no approval channel, but it soft-denies instead of failing: a tool
//!   that would ask is refused, the turn carries on and exits 0. A bypassing session runs
//!   `--dangerously-skip-permissions`, a guarding one `--mode accept-edits`, a denying one
//!   leaves the default mode (everything that asks is refused).
//! - Collaboration tools are the global `crossagents` entry in
//!   `~/.gemini/config/mcp_config.json` plus this process's own
//!   `CROSSAGENTS_URL` / `CROSSAGENTS_AGENT_TOKEN`. agy 1.5.21 has no per-session
//!   MCP flag (`--settings` rejects `mcpServers`) and its headless and ACP
//!   children inherit the process environment, so the token stays in that
//!   environment and is never written into the shared file. Other servers in
//!   the file are left as they are. A server the hub asked to mount besides
//!   `crossagents` cannot be mounted; the session says so.
//! - `agy acp --login` blocks until a code is written to stdin and has no
//!   timeout of its own. Registration does not wait on that, and a logged-out
//!   CLI never reaches an MCP handshake.

mod image_turn;
pub mod login;
mod mcp;
mod session;
mod usage;
pub mod wire;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossagents_core::{
    Capabilities, CliStatus, CoreError, Driver, DriverKind, DriverSession, SessionSpec,
};
use tokio::process::Command;

use crate::locate::Cli;
use crate::process::hide_console;
use session::ATTACHMENTS;
use session::AntigravitySession;

/// Disables the `agy` CLI background auto-updater across all platforms (so it does not
/// spawn `--bg-updater` outside session/account proxy control) and hides Windows consoles.
pub fn prepare_query(command: &mut Command) {
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    hide_console(command);
}

/// Canonical order for Antigravity `--effort` levels.
const EFFORT_ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];

fn effort_unsupported_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower == "auto"
        || lower == "gemini-pro-orchestrator"
        || lower.starts_with("gemini-pro-orchestrator-")
}

/// Effort levels `listed` offers as suffixed variants of a bare base model, in canonical order.
fn listed_efforts_for_base(listed: &[String], base: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for slug in listed {
        if let Some((slug_base, effort)) = crate::acp::wire::split_effort_suffix(slug)
            && slug_base.eq_ignore_ascii_case(base)
        {
            let effort = effort.to_ascii_lowercase();
            if !found.iter().any(|existing| existing == &effort) {
                found.push(effort);
            }
        }
    }
    found.sort_by_key(|e| {
        EFFORT_ORDER
            .iter()
            .position(|k| *k == e.as_str())
            .unwrap_or(EFFORT_ORDER.len())
    });
    found
}

/// Resolves `(model, effort)` into CLI flags `agy` accepts without conflict:
/// - `agy models` lists effort-suffixed slugs (`gemini-4-neon-xhigh`) whose effort is already
///   encoded in `--model`; passing any conflicting `--effort` fails with
///   `--model <slug> conflicts with --effort=<level>`.
/// - `auto` and `gemini-pro-orchestrator*` reject `--effort`.
/// - Bare base models (`gemini-4-neon`) only accept the effort levels their listed variants
///   support (e.g. `gemini-4-neon` has no `max`, `claude-opus-5-5` has no `xhigh`).
pub(crate) fn resolve_model_effort(
    model: Option<&str>,
    effort: Option<&str>,
    listed: &[String],
) -> (Option<String>, Option<String>) {
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    let effort = effort.map(str::trim).filter(|e| !e.is_empty());
    let Some(model) = model else {
        return (None, effort.map(str::to_owned));
    };
    let Some(effort) = effort else {
        return (Some(model.to_owned()), None);
    };
    if effort_unsupported_model(model) || crate::acp::wire::split_effort_suffix(model).is_some() {
        return (Some(model.to_owned()), None);
    }
    if !listed.is_empty() {
        let allowed = listed_efforts_for_base(listed, model);
        if !allowed.is_empty() {
            let supported = allowed.iter().any(|a| a.eq_ignore_ascii_case(effort));
            return (Some(model.to_owned()), supported.then(|| effort.to_owned()));
        }
        if listed.iter().any(|s| s.eq_ignore_ascii_case(model)) {
            return (Some(model.to_owned()), None);
        }
    }
    (Some(model.to_owned()), Some(effort.to_owned()))
}

pub struct AntigravityDriver {
    name: String,
    cli: Cli,
    models: Vec<String>,
    /// What `agy models` answered, once it has.
    listed: Arc<Mutex<Vec<String>>>,
}

impl AntigravityDriver {
    pub fn new(name: impl Into<String>, cli: Cli, models: Vec<String>) -> Self {
        Self {
            name: name.into(),
            cli,
            models,
            listed: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn command(&self, spec: &SessionSpec) -> Result<Vec<String>, CoreError> {
        if let Some(command) = spec.command.clone().filter(|c| !c.is_empty()) {
            return Ok(command);
        }
        self.cli.command().ok_or_else(|| {
            CoreError::Agent(
                self.cli
                    .missing_message(&self.name)
                    .unwrap_or_else(|| format!("the {} CLI is not installed", self.name)),
            )
        })
    }

    async fn session(
        &self,
        id: String,
        spec: SessionSpec,
        resume: Option<String>,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        let command = self.command(&spec)?;
        Ok(Box::new(AntigravitySession::new(
            id,
            command,
            spec,
            resume,
            Arc::clone(&self.listed),
        )))
    }
}

#[async_trait]
impl Driver for AntigravityDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> DriverKind {
        DriverKind::AntigravityNative
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            interrupt: true,
            resume: true,
            set_model: true,
            usage: true,
            attachments: Some(ATTACHMENTS),
            // Conversations are stored per project directory.
            move_cwd: false,
            // Collaboration is available in solo chats and team sessions through
            // the global server and each process's own Hub credentials.
            mcp: true,
            ..Capabilities::default()
        }
    }

    fn models(&self) -> Vec<String> {
        let listed = crate::lock_unpoisoned(&self.listed);
        if !listed.is_empty() {
            return listed.clone();
        }
        drop(listed);
        self.models.clone()
    }

    fn model_efforts(&self, model: &str) -> Option<Vec<String>> {
        let model = model.trim();
        if model.is_empty() {
            return None;
        }
        // `agy models` returns effort-suffixed slugs (`gemini-4-neon-xhigh`) whose effort is
        // already encoded in `--model`, and `auto` / orchestrator models reject `--effort`.
        // Reporting `Some(vec![])` keeps pickers from offering a conflicting `--effort` flag.
        if effort_unsupported_model(model) || crate::acp::wire::split_effort_suffix(model).is_some()
        {
            return Some(Vec::new());
        }
        let listed = crate::lock_unpoisoned(&self.listed);
        if listed.is_empty() {
            return None;
        }
        let levels = listed_efforts_for_base(&listed, model);
        if !levels.is_empty() {
            return Some(levels);
        }
        if listed.iter().any(|s| s.eq_ignore_ascii_case(model)) {
            return Some(Vec::new());
        }
        None
    }

    fn installed(&self) -> bool {
        self.cli.installed()
    }

    async fn cli_status(&self) -> Option<CliStatus> {
        Some(self.cli.status().await)
    }

    /// Asked at hub startup, in the background: local `--version` only (model queries run
    /// through the account provider with per-account proxy enforcement).
    async fn probe_cli(&self) {
        let _ = self.cli.version().await;
    }

    fn refresh_cli(&self) {
        self.cli.forget();
    }

    fn cli_places(&self) -> Vec<String> {
        self.cli.searched()
    }

    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
        self.session(uuid::Uuid::new_v4().to_string(), spec, None)
            .await
    }

    async fn resume(
        &self,
        session_id: &str,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        self.session(session_id.to_owned(), spec, Some(session_id.to_owned()))
            .await
    }
}

#[cfg(test)]
mod tests;
