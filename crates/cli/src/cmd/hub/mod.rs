use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use crossagents_api_types::HealthResponse;
use crossagents_hub::{HOME_ENV, HUB_HOME_ENV, HubConfig, HubFile, Paths};
use serde_json::json;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use super::Context;
use crate::client::Client;
use crate::output::print_json;

mod status;

/// Startup opens the database and restores runtime state; vendor login probes run in the
/// background so they cannot exhaust this readiness deadline.
const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, Subcommand)]
pub enum HubCommand {
    /// Run the hub in the foreground (Ctrl+C to stop).
    Run,
    /// Start the hub in the background.
    Start,
    /// Stop the background hub. Agents in runtime hosts keep working; the next hub takes
    /// them over.
    Stop {
        /// Stop every agent too.
        #[arg(long)]
        agents: bool,
        /// Stop it even from inside one of its own agents.
        #[arg(long)]
        force: bool,
    },
    /// A throwaway dev hub with its own home and port, for checking a build of the hub
    /// without touching the one that runs you.
    #[command(subcommand)]
    Sandbox(SandboxCommand),
    /// Show whether the hub is running, and the agent processes that outlive it.
    Status,
}

pub async fn run(ctx: &Context, cmd: HubCommand) -> Result<()> {
    match cmd {
        HubCommand::Run => run_foreground(&ctx.paths).await,
        HubCommand::Start => start(ctx).await,
        HubCommand::Stop { agents, force } => {
            refuse_own_hub(&ctx.paths, force)?;
            stop(ctx, agents).await
        }
        HubCommand::Sandbox(cmd) => sandbox(ctx, cmd).await,
        HubCommand::Status => status::run(ctx).await,
    }
}

async fn run_foreground(paths: &Paths) -> Result<()> {
    // Defer creating `<home>/logs/` until `crossagents_hub::start` has run `data_format::ensure`
    // so a brand-new home directory is never mistaken for existing data.
    let mut _log_guard = None;
    let result = match HubConfig::load(paths.clone()) {
        Ok(config) => match crossagents_hub::start(config).await {
            Ok(hub) => match init_logging(paths) {
                Ok(guard) => {
                    _log_guard = Some(guard);
                    let token = hub.shutdown_token();
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => hub.shutdown(),
                        _ = token.cancelled() => {}
                    }
                    hub.wait().await
                }
                Err(err) => {
                    hub.shutdown();
                    let _ = hub.wait().await;
                    Err(err)
                }
            },
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    // `hub start` runs this process with stderr discarded, so a failure here would otherwise
    // leave nothing behind but "hub exited during startup": say why in the log (a database
    // from a newer version is the case that matters).
    if let Err(err) = &result {
        if _log_guard.is_none() {
            _log_guard = init_logging(paths).ok();
        }
        let text = format!("{err:#}");
        tracing::error!("hub could not start: {}", text.lines().next().unwrap_or(""));
    }
    result
}

fn init_logging(paths: &Paths) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    std::fs::create_dir_all(paths.logs()).context("cannot create logs directory")?;
    let (file, guard) =
        tracing_appender::non_blocking(tracing_appender::rolling::daily(paths.logs(), "hub.log"));
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file),
        )
        .init();
    Ok(guard)
}

/// The hub described by `hub.json`, if it answers its health check.
pub(super) async fn running_hub(paths: &Paths) -> Result<Option<(HubFile, HealthResponse)>> {
    let Some(hub) = paths.read_hub_file()? else {
        return Ok(None);
    };
    let Ok(client) = Client::for_hub(paths, &hub) else {
        return Ok(None);
    };
    match client.get::<HealthResponse>("/v1/health").await {
        Ok(health) => Ok(Some((hub, health))),
        Err(_) => Ok(None),
    }
}

/// Starts the hub unless it is already running.
pub async fn ensure_running(ctx: &Context) -> Result<()> {
    if running_hub(&ctx.paths).await?.is_some() {
        return Ok(());
    }
    start(ctx).await
}

async fn start(ctx: &Context) -> Result<()> {
    if let Some((hub, _)) = running_hub(&ctx.paths).await? {
        return report_started(ctx, &hub, true);
    }

    let exe = std::env::current_exe().context("cannot locate the crossagents executable")?;
    // Run from a copy, so the build output stays free for the next build.
    let exe = crossagents_hub::shadow::stable_exe(&ctx.paths, &exe).unwrap_or(exe);
    // Where the log ends before this attempt: a reason written after it is this attempt's.
    let log_from = log_tail(&ctx.paths);
    let mut command = std::process::Command::new(exe);
    command
        .args(["hub", "run"])
        .env(HOME_ENV, &ctx.paths.home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    let mut child = command.spawn().context("cannot start the hub process")?;
    let pid = child.id();

    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(exit) = child.try_wait()? {
            bail!(
                "hub exited during startup ({exit}){}",
                explanation(&ctx.paths, log_from.as_ref())
            );
        }
        if let Some((hub, _)) = running_hub(&ctx.paths).await?
            && hub.pid == pid
        {
            return report_started(ctx, &hub, false);
        }
        tokio::time::sleep(POLL).await;
    }
    bail!(
        "hub did not become ready within {}s{}",
        START_TIMEOUT.as_secs(),
        explanation(&ctx.paths, log_from.as_ref())
    )
}

/// `: <why>; see <logs>`, where `<why>` is the error the hub logged after `from`. `hub run`
/// has its stderr discarded (it is a detached process), so the log is the only place its
/// reason is written; without it the GUI could only say "cannot start the local hub".
fn explanation(paths: &Paths, from: Option<&(String, u64)>) -> String {
    let see = format!("; see {}", paths.logs().display());
    match logged_error(paths, from) {
        Some(why) => format!(": {why}{see}"),
        None => see,
    }
}

/// The last `ERROR` line written to `hub.log` after `from` (the newest file when `from` is
/// unknown, or when the log rolled over to a new day since).
fn logged_error(paths: &Paths, from: Option<&(String, u64)>) -> Option<String> {
    let (text, start) = match from {
        Some((name, len)) => match std::fs::read_to_string(paths.logs().join(name)) {
            Ok(text) => {
                let start = (*len as usize).min(text.len());
                (text, start)
            }
            Err(_) => (std::fs::read_to_string(newest_log(paths)?).ok()?, 0),
        },
        None => (std::fs::read_to_string(newest_log(paths)?).ok()?, 0),
    };
    // One line per entry: `<time> ERROR <module>: <message>`. The message is what a user can
    // act on; the module name only repeats this crate's layout.
    text.get(start..)?
        .lines()
        .filter_map(|line| line.split_once(" ERROR ").map(|(_, rest)| rest.trim()))
        .next_back()
        .map(|rest| match rest.split_once(": ") {
            Some((module, message)) if module.starts_with("crossagents") => message.to_owned(),
            _ => rest.to_owned(),
        })
}

/// The log file the hub is writing now: `hub.log.YYYY-MM-DD`, newest first.
fn newest_log(paths: &Paths) -> Option<std::path::PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(paths.logs())
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("hub.log"))
        })
        .collect();
    files.sort();
    files.pop()
}

/// Where the log ends now, so a later reason can be told apart from an earlier one.
fn log_tail(paths: &Paths) -> Option<(String, u64)> {
    let path = newest_log(paths)?;
    let name = path.file_name()?.to_str()?.to_owned();
    let len = std::fs::metadata(&path).ok()?.len();
    Some((name, len))
}

fn report_started(ctx: &Context, hub: &HubFile, already: bool) -> Result<()> {
    if ctx.json {
        return print_json(&json!({
            "running": true, "already_running": already, "port": hub.port, "pid": hub.pid,
            "home": ctx.paths.home,
        }));
    }
    if already {
        println!(
            "hub is already running (port {}, pid {})",
            hub.port, hub.pid
        );
    } else {
        println!("hub started (port {}, pid {})", hub.port, hub.pid);
    }
    Ok(())
}

#[cfg(windows)]
fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    // Else the hub would hold our stdout open (e.g. `$(crossagents hub start)`).
    crossagents_drivers::process::stop_inheriting_std_handles();
}

#[cfg(unix)]
fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // Own process group, so the terminal's Ctrl+C does not reach the hub.
    command.process_group(0);
}

async fn stop(ctx: &Context, agents: bool) -> Result<()> {
    if running_hub(&ctx.paths).await?.is_none() {
        if ctx.json {
            return print_json(&json!({ "running": false }));
        }
        println!("hub is not running");
        return Ok(());
    }
    let path = if agents {
        "/v1/shutdown?stop_agents=true"
    } else {
        "/v1/shutdown"
    };
    ctx.client()?.post_empty(path).await?;
    // Stopping agents waits for their sessions to close.
    let timeout = if agents {
        STOP_TIMEOUT * 6
    } else {
        STOP_TIMEOUT
    };
    let deadline = Instant::now() + timeout;
    while ctx.paths.hub_file().exists() {
        if Instant::now() > deadline {
            bail!("hub did not stop within {}s", timeout.as_secs());
        }
        tokio::time::sleep(POLL).await;
    }
    let left = crossagents_drivers::host::records(&ctx.paths.runtimes()).len();
    if ctx.json {
        return print_json(&json!({ "running": false, "runtimes_left": left }));
    }
    if left > 0 {
        println!("hub stopped; {left} agent process(es) keep running for the next hub");
    } else {
        println!("hub stopped");
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    /// Start a dev hub from this executable (a copy of it, so rebuilding stays possible).
    Start {
        /// Its home; defaults to `$CARGO_TARGET_DIR/dev-hub`, else `./target/dev-hub`.
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// Register this machine's vendor logins as accounts (off: mock and API checks only).
        #[arg(long)]
        detect: bool,
    },
    /// Stop the dev hub and its agents.
    Stop {
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Show whether the dev hub is running.
    Status {
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Start a throwaway hub from this build, have a mock agent answer a message, stop it:
    /// the check a build of the hub has to pass.
    Smoke(super::smoke::SmokeArgs),
}

/// Refuses to stop the hub this process runs under (an agent's shell inherits
/// `CROSSAGENTS_HUB_HOME` from it), unless `force`.
fn refuse_own_hub(paths: &Paths, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    if let Some(own) = std::env::var_os(HUB_HOME_ENV).filter(|v| !v.is_empty())
        && same_dir(std::path::Path::new(&own), &paths.home)
    {
        bail!(
            "this process runs under the hub at {}; stopping it would stop you too. \
             Check a hub build with `crossagents hub sandbox start` instead, or pass --force",
            paths.home.display()
        );
    }
    Ok(())
}

pub(crate) fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    let canon = |p: &std::path::Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Where a dev hub lives unless told: next to the build that runs it.
pub fn sandbox_dir(dir: Option<std::path::PathBuf>) -> Result<std::path::PathBuf> {
    let dir = match dir {
        Some(dir) => dir,
        None => match std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
            Some(target) => std::path::PathBuf::from(target).join("dev-hub"),
            None => std::path::PathBuf::from("target").join("dev-hub"),
        },
    };
    Ok(if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir()?.join(dir)
    })
}

/// A dev hub's `config.toml`: any free port, agents end with it, no vendor logins unless
/// `detect`. Written once; later edits are kept.
pub fn sandbox_config(detect: bool) -> String {
    format!(
        "# A dev hub (crossagents hub sandbox): its own port, nothing outlives it.\n\
         [hub]\nport = 0\nruntime_hosts = false\n\n[accounts]\ndetect = {detect}\n"
    )
}

async fn sandbox(ctx: &Context, cmd: SandboxCommand) -> Result<()> {
    let (dir, action) = match cmd {
        SandboxCommand::Smoke(args) => return super::smoke::run(ctx, args).await,
        SandboxCommand::Start { dir, detect } => (dir, Some(detect)),
        SandboxCommand::Stop { dir } => (dir, None),
        SandboxCommand::Status { dir } => {
            let dev = Context {
                paths: Paths::new(sandbox_dir(dir)?),
                json: ctx.json,
            };
            return status::run(&dev).await;
        }
    };
    let home = sandbox_dir(dir)?;
    if same_dir(&home, &ctx.paths.home) {
        bail!(
            "{} is the hub's own home; give the dev hub another --dir",
            home.display()
        );
    }
    let dev = Context {
        paths: Paths::new(&home),
        json: ctx.json,
    };
    let Some(detect) = action else {
        return stop(&dev, true).await;
    };
    std::fs::create_dir_all(&home).with_context(|| format!("cannot create {}", home.display()))?;
    let config = dev.paths.config();
    if !config.exists() {
        std::fs::write(&config, sandbox_config(detect))
            .with_context(|| format!("cannot write {}", config.display()))?;
    }
    start(&dev).await?;
    if !ctx.json {
        println!("home:    {}", home.display());
        println!(
            "use it:  set CROSSAGENTS_HOME={} for later commands",
            home.display()
        );
        println!(
            "stop it: crossagents hub sandbox stop --dir {}",
            home.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
