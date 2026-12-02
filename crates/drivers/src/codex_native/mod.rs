//! `codex-native`: drives `codex app-server` (JSON-RPC over stdio).
//!
//! One app-server process per Profile and environment (the environment carries the
//! account's `CODEX_HOME`, so accounts never share a process); every session is a thread in
//! that process. The process ends when its last session is closed or suspended. Threads
//! persist in Codex's own rollout files, so a suspended session resumes by thread id in a
//! fresh process.

mod models;
mod router;
mod server;
mod session;
pub mod wire;

pub use models::{cached_model_efforts, parse_model_efforts, parse_model_speeds};
pub use server::relay_overrides;
pub use session::CodexSession;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    AttachmentSupport, Capabilities, CliStatus, CoreError, Driver, DriverKind, DriverSession,
    SessionSpec,
};
use serde_json::{Value, json};
use self::server::AppServer;
use self::wire::{ThreadSettings, method};
use crate::launch;
use crate::locate::Cli;

pub(super) const INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Control requests answer quickly; turns are awaited separately.
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// For interrupting and unsubscribing. Codex never answers an interrupt of a turn that has
/// already ended, which a stop racing the turn's end can send.
pub(super) const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

/// The `codex-native` driver for one Profile.
pub struct CodexNativeDriver {
    name: String,
    /// The launch command as configured (`codex app-server` by default): `app-server` waits
    /// for a program, which the description finds when a session starts.
    command: Vec<String>,
    models: Vec<String>,
    pool: std::sync::Mutex<HashMap<ProcessKey, Weak<AppServer>>>,
    init_locks: std::sync::Mutex<HashMap<ProcessKey, Weak<tokio::sync::Mutex<()>>>>,
    /// The CLI the description names, found whenever a process starts.
    cli: Cli,
}

/// Sessions with the same launch command, environment, and resolved effective proxy share a
/// process (so system-proxy switches start a fresh `app-server` instead of reusing stale routes).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ProcessKey {
    pub(super) command: Vec<String>,
    pub(super) env: Vec<(String, String)>,
    pub(super) resolved_proxy: Option<String>,
}

impl std::fmt::Debug for ProcessKey {
    /// The environment can carry a relay key: only its names are ever printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessKey")
            .field("command", &self.command)
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("resolved_proxy", &self.resolved_proxy)
            .finish()
    }
}

impl CodexNativeDriver {
    /// `cli` is the description's CLI: `native_command` when it gives one, else the `codex`
    /// it describes. `app-server` is added to the program.
    pub fn new(name: impl Into<String>, cli: Cli, models: Vec<String>) -> Self {
        let command = if cli.configured().is_empty() {
            // Unresolved on purpose: the program is found when a process starts, and the
            // key a process is taken over by stays the same across an update.
            vec![cli.default_name().unwrap_or_default(), "app-server".into()]
        } else {
            cli.configured().to_vec()
        };
        Self {
            name: name.into(),
            command,
            models,
            pool: std::sync::Mutex::default(),
            init_locks: std::sync::Mutex::default(),
            cli,
        }
    }

    /// The CLI behind this driver, as this machine has it.
    pub async fn status(&self) -> CliStatus {
        self.cli.status().await
    }

    /// App-server processes currently running for this Profile.
    pub async fn process_count(&self) -> usize {
        self.pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter_map(Weak::upgrade)
            .filter(|s| !s.router.exited.load(Ordering::SeqCst))
            .count()
    }

    fn init_lock_for(&self, key: &ProcessKey) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .init_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }

    fn pooled_server(&self, key: &ProcessKey) -> Option<Arc<AppServer>> {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pool.retain(|_, server| server.strong_count() > 0);
        pool.get(key)
            .and_then(Weak::upgrade)
            .filter(|s| !s.router.exited.load(Ordering::SeqCst))
    }

    fn insert_server(&self, key: ProcessKey, server: &Arc<AppServer>) {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pool.retain(|_, s| s.strong_count() > 0);
        pool.insert(key, Arc::downgrade(server));
    }

    async fn server_for(&self, spec: &SessionSpec) -> Result<Arc<AppServer>, CoreError> {
        let key = self.key_for(spec);
        if let Some(server) = self.pooled_server(&key) {
            return Ok(server);
        }
        let init_lock = self.init_lock_for(&key);
        let _guard = init_lock.lock().await;
        if let Some(server) = self.pooled_server(&key) {
            return Ok(server);
        }
        let server = AppServer::spawn(&key, self.command_for(&key), self.owner_of(&key)).await?;
        self.insert_server(key, &server);
        Ok(server)
    }

    /// The argv a process is started with: the key's program, found now.
    fn command_for(&self, key: &ProcessKey) -> Vec<String> {
        if key.command.first().is_some_and(String::is_empty) {
            // The description names no program to keep unresolved (no `commands`): whatever
            // it finds when the process starts, with the arguments the key carries.
            let mut found = self.cli.command().unwrap_or_default();
            found.extend(key.command.iter().skip(1).cloned());
            return found;
        }
        self.cli.launch(&key.command)
    }

    fn key_for(&self, spec: &SessionSpec) -> ProcessKey {
        ProcessKey {
            command: spec.command.clone().unwrap_or_else(|| self.command.clone()),
            env: wire::sorted_env(&spec.env),
            resolved_proxy: crate::process::effective_proxy_url(&spec.env),
        }
    }

    /// Who may take the process over: this Profile, for the same command and environment.
    fn owner_of(&self, key: &ProcessKey) -> String {
        let text = serde_json::to_string(&(&key.command, &key.env))
            .unwrap_or_else(|_| format!("{:?}:{:?}", key.command, key.env));
        format!("codex-native:{}:{:016x}", self.name, fnv1a(text.as_bytes()))
    }

    /// The process a previous hub left for `spec`'s command and environment, taken over
    /// (or already taken over for another session).
    async fn adopted_server(
        &self,
        spec: &SessionSpec,
    ) -> Result<Option<Arc<AppServer>>, CoreError> {
        let key = self.key_for(spec);
        if let Some(server) = self.pooled_server(&key) {
            return Ok(server.router.adopted.then_some(server));
        }
        let init_lock = self.init_lock_for(&key);
        let _guard = init_lock.lock().await;
        if let Some(server) = self.pooled_server(&key) {
            return Ok(server.router.adopted.then_some(server));
        }
        let Some(launched) = launch::adopt(&self.owner_of(&key)).await else {
            return Ok(None);
        };
        let server = AppServer::start(launched?, true);
        self.insert_server(key, &server);
        Ok(Some(server))
    }
}

/// FNV-1a: a stable hash for naming processes across hub restarts.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(super) fn settings_for(spec: &SessionSpec) -> ThreadSettings {
    let (sandbox, approval_policy) = wire::policies(&spec.agent.config, spec.permission);
    ThreadSettings {
        model: spec.agent.model.clone(),
        cwd: spec.agent.cwd.display().to_string(),
        approval_policy,
        sandbox,
        mcp_servers: spec.mcp_servers.clone(),
        service_tier: speed_of(&spec.agent.config),
    }
}

/// The speed tier the agent's `config.speed` asks for (`priority`, `ultrafast`); `None` is the
/// standard speed.
pub(super) fn speed_of(config: &Value) -> Option<String> {
    config
        .get("speed")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[async_trait]
impl Driver for CodexNativeDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> DriverKind {
        DriverKind::CodexNative
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            interrupt: true,
            // `turn/steer` with the running turn's id (verified against codex-cli
            // 0.166.0-alpha.5.1).
            steer: true,
            mcp: true,
            multi_session: true,
            resume: true,
            move_cwd: true,
            fork: true,
            rollback: true,
            // thread/revert only rewrites history.
            revert_files: false,
            set_model: true,
            structured_diff: true,
            usage: true,
            rate_limits: true,
            permission_callback: true,
            compaction: true,
            // Images go as `localImage`; text is inlined; PDFs, audio, video and other files are
            // passed as path references so Codex can inspect or process them with tools.
            attachments: Some(AttachmentSupport {
                image: true,
                pdf: true,
                text: true,
            }),
        }
    }

    /// The configured models. What Codex lists for an account comes from that account's own
    /// home (`cached_models`); the person's own `~/.codex` is never read.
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
        let server = self.server_for(&spec).await?;
        let settings = settings_for(&spec);
        let response = server
            .request(
                method::THREAD_START,
                wire::thread_start(&settings, spec.instructions.as_deref()),
            )
            .await?;
        let thread_id = wire::thread_id_of(&response)
            .ok_or_else(|| CoreError::Agent("thread/start returned no thread id".into()))?
            .to_owned();
        Ok(Box::new(CodexSession::attach(
            server, thread_id, &spec, settings, &response,
        )))
    }

    async fn resume(
        &self,
        session_id: &str,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        let server = self.server_for(&spec).await?;
        let settings = settings_for(&spec);
        let response = server
            .request(
                method::THREAD_RESUME,
                wire::thread_resume(session_id, &settings),
            )
            .await?;
        let thread_id = wire::thread_id_of(&response)
            .unwrap_or(session_id)
            .to_owned();
        let session = CodexSession::attach(server, thread_id, &spec, settings, &response);
        *crate::lock_unpoisoned(&session.sink.requests) = None;
        Ok(Box::new(session))
    }

    async fn adopt(
        &self,
        session_id: &str,
        turn_running: bool,
        spec: SessionSpec,
    ) -> Result<Option<Box<dyn DriverSession>>, CoreError> {
        let Some(server) = self.adopted_server(&spec).await? else {
            return Ok(None);
        };
        // The thread may have been released (or never loaded) in that process; then the
        // hub resumes it there like any other.
        if let Ok(loaded) = server.request(method::THREAD_LOADED_LIST, json!({})).await
            && let Some(ids) = loaded["data"].as_array()
            && !ids.iter().any(|id| id.as_str() == Some(session_id))
        {
            return Ok(None);
        }
        let settings = settings_for(&spec);
        Ok(Some(Box::new(CodexSession::adopt(
            server,
            session_id.to_owned(),
            &spec,
            settings,
            turn_running,
        ))))
    }
}

#[cfg(test)]
mod tests;
