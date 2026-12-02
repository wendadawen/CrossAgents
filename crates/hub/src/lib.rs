//! The CrossAgents hub: owns all state and serves the local API.

pub(crate) mod accounts;
pub(crate) mod api;
pub mod data_format;
pub(crate) mod network;
pub mod paths;
pub(crate) mod plugins;
pub(crate) mod runtime;
pub mod shadow;
pub(crate) mod transport;
pub(crate) mod workspace;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// Crate-root public facades for external callers and integration tests.
pub mod api_bytes {
    pub const MAX_RAW_FILE_BYTES: u64 = 64 * 1024 * 1024;
}
pub mod collab {
    pub const URL_ENV: &str = "CROSSAGENTS_URL";
    pub const TOKEN_ENV: &str = "CROSSAGENTS_AGENT_TOKEN";
}
pub mod event_log {
    use std::path::{Path, PathBuf};

    use chrono::NaiveDate;

    /// The file holding `date`'s events.
    pub fn file(dir: &Path, date: NaiveDate) -> PathBuf {
        crate::runtime::event_log::file(dir, date)
    }
}
pub mod shims {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use crate::Paths;

    /// `<home>/shims/<version>`: where this executable's shims are.
    pub fn dir(paths: &Paths) -> PathBuf {
        crate::plugins::shims::dir(paths)
    }

    /// One shim file in `dir`: `cargo.exe` on Windows, `cargo` elsewhere.
    pub fn file(dir: &Path, name: &str) -> PathBuf {
        crate::plugins::shims::file(dir, name)
    }

    /// The shim name `argv[0]` asks for, if any.
    pub fn invoked_as(argv0: &OsStr) -> Option<&'static str> {
        crate::plugins::shims::invoked_as(argv0)
    }

    /// The real `name` on this process's `PATH`, skipping `skip`.
    pub fn real(name: &str, skip: &Path) -> Option<PathBuf> {
        crate::plugins::shims::real(name, skip)
    }
}
pub use transport::devices;
pub use workspace::trace;

/// Acquires a `std::sync::Mutex`, recovering the inner value if poisoned.
pub(crate) fn lock_unpoisoned<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Acquires a `std::sync::RwLock` for reading, recovering the inner value if poisoned.
pub(crate) fn read_unpoisoned<T>(m: &std::sync::RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    m.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Acquires a `std::sync::RwLock` for writing, recovering the inner value if poisoned.
pub(crate) fn write_unpoisoned<T>(m: &std::sync::RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    m.write().unwrap_or_else(std::sync::PoisonError::into_inner)
}

use std::fs::{File, TryLockError};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use crossagents_core::{EventBus, EventKind, EventSink, Store};
use crossagents_orchestrator::{GitWorkspaces, Orchestrator, OrchestratorConfig, ShellVerifier};
use crossagents_store_sqlite::SqliteStore;

use crate::accounts::Accounts;
use crate::runtime::collab::{CollabSetup, HubHost};
use crossagents_plugins::antigravity_account::AntigravityAccounts;
use crossagents_plugins::claude_account::ClaudeAccounts;
use crossagents_plugins::codebuddy_account::CodebuddyAccounts;
use crossagents_plugins::codex_account::CodexAccounts;
use crossagents_plugins::cursor_account::CursorAccounts;
use crossagents_plugins::qoder_account::QoderAccounts;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crossagents_plugins::PluginRegistry;
pub use paths::{DEFAULT_PORT, HOME_ENV, HUB_HOME_ENV, HubConfig, HubFile, Paths};
pub use runtime::{AgentTokens, Runtime};

/// A hub serving in the background of the current process.
pub struct RunningHub {
    pub addr: SocketAddr,
    pub token: String,
    /// The read-only token.
    pub read_token: String,
    pub bus: Arc<EventBus>,
    pub runtime: Arc<Runtime>,
    pub orchestrator: Arc<Orchestrator>,
    /// The agents' session tokens (`/v1/me`).
    pub agent_tokens: Arc<AgentTokens>,
    shutdown: CancellationToken,
    task: JoinHandle<Result<()>>,
}

impl RunningHub {
    /// Cancelling this token stops the hub.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Waits until the hub has stopped (after [`Self::shutdown`] or `POST /v1/shutdown`).
    pub async fn wait(self) -> Result<()> {
        self.task.await.context("hub task panicked")?
    }
}

/// Starts the hub: takes the single-instance lock, opens the store, binds the API and
/// writes `hub.json`. Returns once the hub is accepting connections.
pub async fn start(config: HubConfig) -> Result<RunningHub> {
    let paths = config.paths.clone();
    std::fs::create_dir_all(&paths.home)
        .with_context(|| format!("cannot create {}", paths.home.display()))?;

    let lock = acquire_lock_waiting(&paths).await?;
    // Data of another format is moved aside before anything reads it: a clean start.
    let fresh_start = data_format::ensure(&paths.home, || data_format::stop_old_hosts(paths.runtimes()))
        .await?
        .map(|moved| moved.notice());
    // `cargo` in a run worktree is this executable. Failing to
    // place the shims is not fatal: the worktrees then run the real programs directly, which
    // is what happened before them.
    let shims = match plugins::shims::ensure(&paths) {
        Ok(dir) => Some(dir),
        Err(err) => {
            tracing::warn!(error = %err, "cannot install the shims; run worktrees will not hold their resources for plain commands");
            None
        }
    };
    // The common user-tool directories a desktop-launched hub's `PATH` lacks: the checks and
    // setup of a run get them appended, as the agents' sessions already do.
    let tool_dirs = crossagents_drivers::process::common_tool_dirs();
    let token = ensure_token(&paths)?;
    let read_token = ensure_token_at(&paths.token_read())?;
    let store = Arc::new(SqliteStore::open(&paths.db()).await?);
    // Every event goes to a JSON-lines file per day as well: that history can be read with no
    // window open. The sink holds the writer, so it lives as long as the bus.
    let mut bus = EventBus::new(store.clone() as Arc<dyn Store>);
    if config.event_log {
        bus = bus.with_sink(runtime::event_log::EventLog::spawn(paths.logs()) as Arc<dyn EventSink>);
    }
    // Each turn's round (`agent.round`) is written from the events themselves (rounds.rs).
    let (round_sink, rounds) = runtime::rounds::RoundSink::new();
    bus = bus.with_sink(round_sink as Arc<dyn EventSink>);
    let bus = Arc::new(bus);
    runtime::rounds::publish_rounds(Arc::downgrade(&bus), rounds);
    // Where this hub's events begin; the previous hub's are before.
    let start_seq = store.latest_event_seq().await?;
    let hosted = config.runtime_host.is_some();
    match &config.runtime_host {
        Some(command) => crossagents_drivers::host::enable(crossagents_drivers::host::Settings {
            command: command.clone(),
            dir: paths.runtimes(),
        }),
        None => crossagents_drivers::host::disable(),
    }

    let codex_accounts = match &config.codex_usage_url {
        Some(url) => CodexAccounts::with_usage_url(url.clone()),
        None => CodexAccounts::default(),
    };
    // A login is a process the hub starts and watches: the helper is this executable's
    // hidden subcommand. The stable copy of it when hosts run from one, so the helper
    // survives a rebuild the way they do.
    let login_helper = |command: &str| -> Option<Vec<String>> {
        config
            .runtime_host
            .as_ref()
            .and_then(|runtime| runtime.first())
            .map(|exe| vec![exe.clone(), command.to_owned()])
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|exe| vec![exe.display().to_string(), command.to_owned()])
            })
    };
    let network = Arc::new(network::NetworkService::load(
        paths.network(),
        config.enforce_network_guard,
    ));
    let accounts = Arc::new(
        Accounts::new(
            bus.clone(),
            vec![
                Arc::new(codex_accounts),
                Arc::new(ClaudeAccounts::default()),
                Arc::new(CodebuddyAccounts::default()),
                Arc::new(CursorAccounts::default()),
                Arc::new(AntigravityAccounts::with_login(login_helper("agy-login"))),
                Arc::new(QoderAccounts::default()),
            ],
            paths.accounts(),
        )
        .with_network(network.clone())
        .with_egress(
            config.egress_default,
            config.egress_by_provider.clone(),
            config.egress_by_account.clone(),
        )
        .with_fingerprint(
            config.egress_echo_url.clone(),
            config.egress_history_days,
            config.egress_block_country_change,
        ),
    );
    accounts.watch();
    let tokens = Arc::new(AgentTokens::load(paths.agent_tokens()));
    let (plugins, plugin_warnings) = PluginRegistry::load(&config.plugins, &paths.plugins());
    for warning in &plugin_warnings {
        tracing::warn!("skipping plugin: {warning}");
    }
    let setup = Arc::new(CollabSetup {
        tokens: tokens.clone(),
        accounts: accounts.clone(),
        // Cheap to clone: clones share the descriptions and the drivers, so a session's
        // version gate reads the same CLI status `/v1/plugins` reports.
        plugins: plugins.clone(),
        mcp_command: match &config.mcp_command {
            Some(command) => command.clone(),
            None => default_mcp_command()?,
        },
        extra_mcp: config.mcp_servers.clone(),
        url: OnceLock::new(),
        worktrees: paths.home.join("worktrees"),
        shims: shims.clone(),
        tool_dirs: tool_dirs.clone(),
        orchestrator: Arc::new(OnceLock::new()),
    });
    let cli_runs = Arc::new(plugins::cli_runs::CliRuns::load(paths.cli_runs()));
    let runtime = Arc::new(
        Runtime::new(bus.clone(), plugins)
            .with_cli_runs(cli_runs.clone())
            .map_err(anyhow::Error::msg)?
            .with_setup(setup.clone())
            .map_err(anyhow::Error::msg)?
            .with_notice_windows(config.notice_batch_quiet, config.notice_batch_max),
    );
    let stopper: Arc<dyn crate::accounts::AgentStopper> = runtime.clone();
    accounts.set_stopper(Arc::downgrade(&stopper));
    runtime.watch_moves();
    runtime.watch_replies();
    // Each CLI is asked its version in the background, in parallel: `GET /v1/plugins`
    // reports it once it answers and never waits for a subprocess.
    // Asking again later (an install, `POST /v1/plugins/refresh`) goes through `Refresher`,
    // which also says `plugin.changed` when a probe ends.
    for driver in runtime.plugins().defaults() {
        tokio::spawn(async move { driver.probe_cli().await });
    }
    let refresher = Arc::new(plugins::refresh::Refresher::new());
    let model_choice = Arc::new(plugins::models::ModelChoice::load(paths.models()));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
        .await
        .with_context(|| format!("cannot bind 127.0.0.1:{}", config.port))?;
    let addr = listener.local_addr()?;
    let _ = setup.url.set(format!("http://{addr}"));

    // What the previous hub left: processes to take over, turns lost, messages waiting.
    let hub_state = HubState::load(&paths);
    let recovery = runtime.recover(hub_state.since).await?;
    tokens
        .retain(&recovery.adopted.iter().copied().collect())
        .await;
    if !recovery.adopted.is_empty() || !recovery.interrupted.is_empty() || recovery.requeued > 0 {
        tracing::info!(
            adopted = recovery.adopted.len(),
            interrupted = recovery.interrupted.len(),
            requeued = recovery.requeued,
            released = recovery.released,
            "picked up after the previous hub"
        );
    }
    // Look back from here next time, or from as far back as something is still unfinished.
    let keep_window = recovery.requeued > 0 || !recovery.adopted.is_empty();
    HubState {
        since: Some(match hub_state.since {
            Some(since) if keep_window => since,
            _ => start_seq,
        }),
    }
    .save(&paths);

    let orchestrator = Orchestrator::new(
        store.clone() as Arc<dyn Store>,
        bus.clone(),
        Arc::new(HubHost {
            runtime: runtime.clone(),
            bus: bus.clone(),
            accounts: accounts.clone(),
            models: model_choice.clone(),
            home: paths.home.clone(),
        }),
        Arc::new(GitWorkspaces),
        Arc::new(ShellVerifier {
            worktrees: Some(paths.home.join("worktrees")),
            locks: Some(paths.home.join("locks")),
            shims: shims.clone(),
            tool_dirs: tool_dirs.clone(),
            ..ShellVerifier::default()
        }),
        OrchestratorConfig {
            worktrees: paths.home.join("worktrees"),
            locks: paths.home.join("locks"),
            shims,
            tool_dirs,
            build_cache_limit: config.build_cache_limit,
        },
    );
    let _ = setup.orchestrator.set(orchestrator.clone());
    orchestrator.watch();
    orchestrator.prune_build_cache();
    // Retry what an earlier hub could not delete (a Windows lock on a build directory, a
    // checkout whose lead was mid-turn when the hub stopped).
    {
        let orchestrator = orchestrator.clone();
        tokio::spawn(async move {
            orchestrator.sweep_worktrees().await;
            // An apply the last hub was in the middle of, or owed when it stopped, is
            // finished.
            orchestrator.recover_inplace_applies().await;
        });
    }
    if let Err(err) = orchestrator.settle_claims().await {
        tracing::warn!(error = %err, "cannot drop stale claims");
    }
    orchestrator.resume().await?;

    let started_at = Utc::now();
    let hub_file = HubFile {
        pid: std::process::id(),
        port: addr.port(),
        version: VERSION.into(),
        started_at,
        exe: std::env::current_exe().ok(),
    };
    // Atomic: `hub start` polls this file and must never read it half-written.
    crate::paths::write_atomic(&paths.hub_file(), &serde_json::to_vec_pretty(&hub_file)?)
        .context("cannot write hub.json")?;

    let shutdown = CancellationToken::new();
    // Vendor status/model probes can take tens of seconds. Serve first; account.created
    // events refresh clients as local logins are discovered, without delaying hub readiness.
    let account_start = tokio::spawn({
        let accounts = accounts.clone();
        let shutdown = shutdown.clone();
        let detect = config.detect_accounts;
        async move {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {}
                _ = async {
                    if detect && let Err(err) = accounts.detect_defaults().await {
                        tracing::warn!(error = %err, "cannot register local logins as accounts");
                    }
                    accounts.warm();
                } => {}
            }
        }
    });
    let stop_agents = Arc::new(AtomicBool::new(!hosted));
    Arc::new(runtime::notice_loop::Notices {
        bus: bus.clone(),
        runtime: runtime.clone(),
        orchestrator: orchestrator.clone(),
    })
    .start(shutdown.clone());
    let terminals = workspace::terminal::Terminals::new(config.terminal_shell.clone(), config.terminal_idle);
    crossagents_drivers::launch::set_system_host_observer(terminals.clone());
    terminals.start_reclaiming(shutdown.clone());
    let agent_tokens = tokens.clone();
    let web_push = Arc::new(
        transport::web_push::WebPushService::with_network(&paths.home, network.clone())
            .map_err(anyhow::Error::msg)?,
    );
    web_push.clone().watch(bus.clone(), shutdown.clone());
    let state = Arc::new(api::AppState {
        devices: Default::default(),
        bus: bus.clone(),
        runtime: runtime.clone(),
        orchestrator: orchestrator.clone(),
        accounts: accounts.clone(),
        models: model_choice,
        tokens,
        token: token.clone(),
        read_token: read_token.clone(),
        home: paths.home.clone(),
        fresh_start,
        started_at,
        shutdown: shutdown.clone(),
        stop_agents: stop_agents.clone(),
        url: format!("http://{addr}"),
        installer: Arc::new(plugins::install::Installer::new()),
        refresher,
        cli_runs,
        self_check: Arc::new(plugins::self_check::SelfCheck::new()),
        terminals: terminals.clone(),
        link: Arc::new(transport::link::LinkService::with_network(&paths.home, network.clone())),
        network,
        web_push,
        folds: Default::default(),
    });
    state
        .self_check
        .watch(bus.clone(), state.cli_runs.clone(), accounts.clone());
    // The hole-punching entrance, when the person left it on.
    state.link.resume(&state, addr).await;
    let link = state.link.clone();
    bus.publish(EventKind::HubStarted {
        version: VERSION.into(),
    })
    .await?;
    tracing::info!(%addr, home = %paths.home.display(), "hub started");

    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        let bus = bus.clone();
        let runtime = runtime.clone();
        let stop_agents = stop_agents.clone();
        async move {
            let served = axum::serve(listener, api::router(state))
                .with_graceful_shutdown(shutdown.clone().cancelled_owned())
                .await;
            // Make sure SSE streams end even if serve failed.
            shutdown.cancel();
            link.stop().await;
            let _ = account_start.await;
            terminals.stop_all();
            if stop_agents.load(Ordering::SeqCst) {
                runtime.stop_all().await;
            } else {
                // Agents in runtime hosts go on; the next hub takes them over.
                runtime.leave().await;
            }
            if let Err(err) = bus.publish(EventKind::HubStopping).await {
                tracing::warn!(error = %err, "cannot record hub.stopping");
            }
            store.close().await;
            if let Err(err) = std::fs::remove_file(paths.hub_file()) {
                tracing::warn!(error = %err, "cannot remove hub.json");
            }
            drop(lock);
            tracing::info!("hub stopped");
            served.context("API server failed")
        }
    });

    Ok(RunningHub {
        addr,
        token,
        read_token,
        bus,
        runtime,
        orchestrator,
        agent_tokens,
        shutdown,
        task,
    })
}

/// `hub-state.json`: where the next hub looks back from for unfinished work.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct HubState {
    since: Option<u64>,
}

impl HubState {
    fn load(paths: &Paths) -> Self {
        std::fs::read(paths.hub_state())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, paths: &Paths) {
        let text = serde_json::to_string(self).unwrap_or_default();
        if let Err(err) = std::fs::write(paths.hub_state(), text) {
            tracing::warn!(error = %err, "cannot write hub-state.json");
        }
    }
}

/// `<this executable> mcp`.
fn default_mcp_command() -> Result<Vec<String>> {
    let exe = std::env::current_exe().context("cannot locate the crossagents executable")?;
    Ok(vec![exe.display().to_string(), "mcp".into()])
}

/// Runs the hub until `stop` resolves or a client calls `POST /v1/shutdown`.
pub async fn run(config: HubConfig, stop: impl Future<Output = ()>) -> Result<()> {
    let hub = start(config).await?;
    let token = hub.shutdown_token();
    tokio::select! {
        _ = stop => hub.shutdown(),
        _ = token.cancelled() => {}
    }
    hub.wait().await
}

/// How long a lock that is held is tried again before another hub is said to run.
const LOCK_GRACE: Duration = Duration::from_secs(3);

/// [`acquire_lock`], tried again for [`LOCK_GRACE`] while it is held. A hub that just
/// stopped can leave its lock held for a moment: a process forked while it ran (to start an
/// agent, git, a check) shares the locked file until it execs, and a hub started right after
/// (a restart, an update) would otherwise take that for another hub.
async fn acquire_lock_waiting(paths: &Paths) -> Result<File> {
    let deadline = tokio::time::Instant::now() + LOCK_GRACE;
    loop {
        match acquire_lock(paths) {
            Err(err)
                if err.downcast_ref::<LockHeld>().is_some()
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => return other,
        }
    }
}

/// `hub.lock` is held by another process.
#[derive(Debug)]
struct LockHeld(PathBuf);

impl std::fmt::Display for LockHeld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a hub is already running for {} (hub.lock is held)",
            self.0.display()
        )
    }
}

impl std::error::Error for LockHeld {}

fn acquire_lock(paths: &Paths) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock())
        .context("cannot open hub.lock")?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(LockHeld(paths.home.clone()).into()),
        Err(TryLockError::Error(e)) => Err(e).context("cannot lock hub.lock"),
    }
}

/// Reads the API token, generating one on first start.
fn ensure_token(paths: &Paths) -> Result<String> {
    ensure_token_at(&paths.token())
}

/// Reads the token in `path`, generating one when there is none.
fn ensure_token_at(path: &std::path::Path) -> Result<String> {
    if let Ok(token) = std::fs::read_to_string(path)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_owned());
    }
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    write_private(path, &token).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(token)
}

#[cfg(unix)]
pub(crate) fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?
        .write_all(contents.as_bytes())
}

#[cfg(not(unix))]
pub(crate) fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    std::fs::write(path, contents)
}
