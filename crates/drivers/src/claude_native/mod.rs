//! `claude-native`: drives Claude Code through its stream-json control protocol, the one the
//! Agent SDK speaks (`claude -p --input-format stream-json --output-format stream-json`).
//!
//! One process per session. Sessions persist in Claude Code's own transcripts (under the
//! account's `CLAUDE_CONFIG_DIR`), so a suspended session resumes by id in a new process,
//! from any directory. We choose the session id (`--session-id`) and every user message's
//! uuid, so turns can be named for forks without asking Claude Code. Protocol notes:


pub(crate) mod dialect;
mod dispatch;
pub(crate) mod fork_driver;
mod probe;
mod session;
mod shared;
pub mod wire;

pub use probe::{auth_status, probe_account};
use session::ClaudeSession;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    AttachmentSupport, Capabilities, CliStatus, CoreError, Driver, DriverKind, DriverSession,
    PermissionPolicy, SessionSpec,
};
use serde_json::Value;
use self::dialect::{ClaudeHooks, StreamJsonHooks};
use self::wire::{Flavor, Launch, Start};
use crate::launch;
use crate::locate::Cli;


/// `entrypoint` of the sessions CrossAgents starts, in Claude Code's transcripts.
pub(crate) const ENTRYPOINT: &str = "crossagents";

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// For interrupting and reading the quota after a turn.
pub(super) const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const WRITER_CLOSE: Duration = Duration::from_secs(1);
/// For a resumed CodeBuddy session to replay its history (read from disk, so quick).
pub(super) const REPLAY_TIMEOUT: Duration = Duration::from_secs(15);
/// `get_usage` asks claude.ai; once a minute is plenty.
pub(super) const LIMITS_EVERY: Duration = Duration::from_secs(60);

/// The `claude-native` driver for one Profile.
pub struct ClaudeNativeDriver {
    name: String,
    models: Vec<String>,
    flavor: Flavor,
    hooks: Arc<dyn StreamJsonHooks>,
    /// The CLI the description names, found again whenever a session starts
    cli: Cli,
}

impl ClaudeNativeDriver {
    /// `cli` is the description's CLI: `native_command` when it gives one, else whatever the
    /// description finds. The stream-json arguments are added to it.
    pub fn new(name: impl Into<String>, cli: Cli, models: Vec<String>) -> Self {
        Self::with_dialect(name, cli, models, Flavor::Claude, Arc::new(ClaudeHooks))
    }

    /// The same protocol, launched with the flags `flavor` and `hooks` define.
    pub(crate) fn with_dialect(
        name: impl Into<String>,
        cli: Cli,
        models: Vec<String>,
        flavor: Flavor,
        hooks: Arc<dyn StreamJsonHooks>,
    ) -> Self {
        Self {
            name: name.into(),
            models,
            flavor,
            hooks,
            cli,
        }
    }

    /// The CLI behind this driver, as this machine has it.
    pub(crate) async fn status(&self) -> CliStatus {
        self.cli.status().await
    }

    /// The command a session runs: the agent's own when it names one, else the CLI the
    /// description finds now -- installed, moved or updated since the hub started.
    fn command_for(&self, spec: &SessionSpec) -> Vec<String> {
        command_for(&self.cli, spec)
    }

    fn runtime_for(&self, spec: &SessionSpec) -> session::SessionRuntime {
        session::SessionRuntime {
            command: self.command_for(spec),
            cli: self.cli.clone(),
            flavor: self.flavor,
            hooks: self.hooks.clone(),
        }
    }

    async fn start(&self, spec: SessionSpec, start: Start) -> Result<ClaudeSession, CoreError> {
        let runtime = self.runtime_for(&spec);
        ClaudeSession::spawn(runtime, launch_for(&spec), start, spec).await
    }
}

pub(super) fn command_for(cli: &Cli, spec: &SessionSpec) -> Vec<String> {
    match &spec.command {
        Some(command) => cli.launch(command),
        None => cli.command().unwrap_or_else(|| {
            cli.default_name()
                .map(|name| vec![name])
                .unwrap_or_default()
        }),
    }
}

pub(super) fn launch_for(spec: &SessionSpec) -> Launch {
    let config = &spec.agent.config;
    let text = |key: &str| config.get(key).and_then(Value::as_str).map(str::to_owned);
    let permission_mode = text("permission_mode");
    Launch {
        model: spec.agent.model.clone(),
        effort: text("effort"),
        // An explicit permission mode replaces the bypass.
        bypass: spec.permission == PermissionPolicy::Bypass && permission_mode.is_none(),
        permission_mode,
        mcp_servers: spec.mcp_servers.clone(),
        env: spec.env.clone(),
        instructions: spec.instructions.clone(),
        setting_sources: text("setting_sources")
            .unwrap_or_else(|| wire::DEFAULT_SETTING_SOURCES.into()),
        // Off unless `config.allow_hooks` says so: the project settings the sources above
        // load can run hooks, and only the person may turn that on (crate::hooks).
        allow_hooks: crate::hooks::allowed(config),
    }
}

pub(super) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[async_trait]
impl Driver for ClaudeNativeDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> DriverKind {
        DriverKind::ClaudeNative
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            interrupt: true,
            // Claude Code reads a message written while a turn runs at its next tool
            // boundary: measured with claude 2.1.317, a steer written during a 12 s tool
            // was read right after the tool result and changed the turn's answer. CodeBuddy
            // only reads between turns, so its flavor stays off.
            steer: self.flavor.caps().steer,
            mcp: true,
            multi_session: false,
            resume: true,
            move_cwd: true,
            fork: true,
            // `rewind_files` undoes files but the history rewind needs a new session id;
            // not wired yet.
            rollback: false,
            revert_files: false,
            set_model: true,
            structured_diff: false,
            usage: true,
            rate_limits: true,
            permission_callback: true,
            compaction: true,
            // stream-json content blocks: images and PDFs as such, text inlined
            attachments: Some(AttachmentSupport::ALL),
        }
    }

    fn models(&self) -> Vec<String> {
        self.models.clone()
    }

    fn installed(&self) -> bool {
        self.cli.installed()
    }

    async fn cli_status(&self) -> Option<CliStatus> {
        Some(self.status().await)
    }

    /// Asked at hub startup, in the background: `/v1/plugins` never waits for it.
    async fn probe_cli(&self) {
        let _ = self.cli.version().await;
    }

    /// After an install or an upgrade: the file the cache named may be gone or replaced.
    fn refresh_cli(&self) {
        self.cli.forget();
    }

    fn cli_places(&self) -> Vec<String> {
        self.cli.searched()
    }

    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
        Ok(Box::new(self.start(spec, Start::New(new_id())).await?))
    }

    async fn resume(
        &self,
        session_id: &str,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        Ok(Box::new(
            self.start(spec, Start::Resume(session_id.to_owned()))
                .await?,
        ))
    }

    async fn adopt(
        &self,
        session_id: &str,
        turn_running: bool,
        spec: SessionSpec,
    ) -> Result<Option<Box<dyn DriverSession>>, CoreError> {
        let Some(launched) = launch::adopt(&owner_of(self.flavor, session_id)).await else {
            return Ok(None);
        };
        let runtime = self.runtime_for(&spec);
        Ok(Some(Box::new(ClaudeSession::adopt(
            launched?,
            session_id.to_owned(),
            runtime,
            spec,
            turn_running,
        ))))
    }
}

/// Who may take a session's process over: the session itself.
pub(super) fn owner_of(flavor: Flavor, session_id: &str) -> String {
    format!("claude-native:{}:{session_id}", flavor.program())
}

#[cfg(test)]
mod tests;
