//! Starting agent processes: directly as children of the hub, or in a runtime host that
//! outlives it ([`crate::host`]). Drivers see the same [`Launched`] either way.
//!
//! A direct child goes in a Windows Job Object owned by the hub, so its whole tree ends
//! with the hub, crash included: no orphans.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossagents_core::process::Job;
use crossagents_core::{CoreError, EGRESS_ENV, ExitCause};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Command;
use tokio::sync::{Notify, watch};

use crate::host::{self, HostSpec};
use crate::process::{StderrTail, hide_console};

pub type BoxRead = Box<dyn AsyncRead + Send + Unpin>;
pub type BoxWrite = Box<dyn AsyncWrite + Send + Unpin>;

/// What to start.
#[derive(Debug, Clone, Default)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Variables of the hub's environment the agent must not inherit.
    pub env_remove: Vec<String>,
    /// Set when a later hub may take the process over (see [`adopt`]): it then runs in a
    /// runtime host, if hosts are enabled. E.g. `claude-native:claude:<session id>`.
    pub owner: Option<String>,
    /// For people, e.g. `codex app-server`.
    pub label: String,
}

/// A started (or adopted) agent process.
pub struct Launched {
    pub stdin: BoxWrite,
    pub stdout: BoxRead,
    pub stderr: StderrTail,
    pub process: ProcessHandle,
}

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitInfo {
    pub cause: ExitCause,
    pub code: Option<i32>,
}

impl ExitInfo {
    pub(crate) fn from_code(code: Option<i32>, killed: bool) -> Self {
        let cause = if killed {
            ExitCause::Killed
        } else if code == Some(0) {
            ExitCause::Exited
        } else {
            ExitCause::Crashed
        };
        Self { cause, code }
    }

    /// `"<what> crashed (exit code 3)"`.
    pub(crate) fn describe(&self, what: &str) -> String {
        format!("{what} {}", self.cause.describe(self.code))
    }
}

pub(crate) trait Killer: Send + Sync {
    fn kill(&self);
}

/// Descriptor of a system-level driver CLI process hosted on this node.
#[derive(Debug, Clone)]
pub struct SystemHostInfo {
    pub id: String,
    pub label: String,
    pub cwd: PathBuf,
    pub owner_agent: Option<String>,
}

/// Hook for the node's terminal manager to observe system-tier CLI hosts.
pub trait SystemHostObserver: Send + Sync {
    fn started(&self, info: SystemHostInfo, killer: Arc<dyn Fn() + Send + Sync>);
    fn exited(&self, id: &str, code: Option<i32>);
}

/// The observers of the hubs in this process, oldest first. A process normally runs one hub;
/// tests run several at once, and a launch cannot tell which of them it is for.
static SYSTEM_HOST_OBSERVERS: std::sync::Mutex<Vec<std::sync::Weak<dyn SystemHostObserver>>> =
    std::sync::Mutex::new(Vec::new());

fn live_observers() -> Vec<Arc<dyn SystemHostObserver>> {
    let mut observers = crate::lock_unpoisoned(&SYSTEM_HOST_OBSERVERS);
    observers.retain(|o| o.strong_count() > 0);
    observers
        .iter()
        .filter_map(std::sync::Weak::upgrade)
        .collect()
}

/// Registers the observer notified whenever a direct/ConPTY driver CLI starts or exits: the
/// newest one still registered is told. It is held weakly, and leaves with
/// [`remove_system_host_observer`] or when dropped.
pub fn set_system_host_observer(observer: Arc<dyn SystemHostObserver>) {
    crate::lock_unpoisoned(&SYSTEM_HOST_OBSERVERS).push(Arc::downgrade(&observer));
}

/// Takes `observer` (by address) off the list: its hub is stopping.
pub fn remove_system_host_observer(observer: *const ()) {
    crate::lock_unpoisoned(&SYSTEM_HOST_OBSERVERS)
        .retain(|o| o.strong_count() > 0 && o.as_ptr().cast::<()>() != observer);
}

/// Whether `observer` (by address) is the only hub observing launches in this process, so
/// every CLI it was told about is its own hub's.
pub fn sole_system_host_observer(observer: *const ()) -> bool {
    let live = live_observers();
    live.len() == 1 && Arc::as_ptr(&live[0]).cast::<()>() == observer
}

fn notify_system_host(spec: &LaunchSpec, launched: &Launched) {
    let Some(observer) = live_observers().pop() else {
        return;
    };
    let id = format!("sys-{}", uuid::Uuid::now_v7().simple());
    let label = if spec.label.is_empty() {
        spec.program.display().to_string()
    } else {
        spec.label.clone()
    };
    let killer = launched.process.killer.clone();
    observer.started(
        SystemHostInfo {
            id: id.clone(),
            label,
            cwd: spec.cwd.clone(),
            owner_agent: spec.owner.clone(),
        },
        Arc::new(move || killer.kill()),
    );
    let mut exit_rx = launched.process.exit.clone();
    tokio::spawn(async move {
        let code = loop {
            if let Some(info) = *exit_rx.borrow() {
                break info.code;
            }
            if exit_rx.changed().await.is_err() {
                break None;
            }
        };
        observer.exited(&id, code);
    });
}

/// Owns the process: dropping it stops the process, unless the hub is leaving its hosted
/// processes running ([`host::leave`]).
pub struct ProcessHandle {
    #[cfg(windows)]
    pid: Option<u32>,
    /// Runs in a host; the hub generation that owns it.
    hosted: Option<u64>,
    exit: watch::Receiver<Option<ExitInfo>>,
    killer: Arc<dyn Killer>,
    _detach_feed: Option<std::sync::Mutex<tokio::sync::oneshot::Receiver<tokio::io::DuplexStream>>>,
}

impl ProcessHandle {
    pub(crate) fn new(
        pid: Option<u32>,
        hosted: Option<u64>,
        exit: watch::Receiver<Option<ExitInfo>>,
        killer: Arc<dyn Killer>,
    ) -> Self {
        #[cfg(not(windows))]
        let _ = pid;
        Self {
            #[cfg(windows)]
            pid,
            hosted,
            exit,
            killer,
            _detach_feed: None,
        }
    }

    pub(crate) fn with_detach_feed(
        mut self,
        rx: tokio::sync::oneshot::Receiver<tokio::io::DuplexStream>,
    ) -> Self {
        self._detach_feed = Some(std::sync::Mutex::new(rx));
        self
    }

    /// The agent's process id.
    #[cfg(windows)]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Runs in a runtime host, so it survives the hub.
    pub fn outlives_hub(&self) -> bool {
        self.hosted.is_some()
    }

    fn left(&self) -> bool {
        self.hosted.is_some_and(host::left)
    }

    /// Asks the process (and its tree) to stop; does not wait.
    pub fn start_kill(&self) {
        if !self.left() {
            self.killer.kill();
        }
    }

    /// How it ended, once it has.
    pub(crate) fn exit_info(&self) -> Option<ExitInfo> {
        *self.exit.borrow()
    }

    /// Waits for the process to end.
    #[cfg(any(windows, test))]
    pub(crate) async fn wait(&self) -> Option<ExitInfo> {
        let mut exit = self.exit.clone();
        exit.wait_for(Option::is_some).await.ok().and_then(|e| *e)
    }

    /// [`Self::wait`], giving up after `within`.
    pub async fn exit_within(&self, within: Duration) -> Option<ExitInfo> {
        self.watch().within(within).await
    }

    /// Watches for the end without owning the process.
    pub(crate) fn watch(&self) -> ExitWatch {
        ExitWatch(self.exit.clone())
    }
}

/// Learns how a process ended, without keeping it alive.
#[derive(Clone)]
pub(crate) struct ExitWatch(watch::Receiver<Option<ExitInfo>>);

impl ExitWatch {
    /// How it ended, waiting up to `within` for it to end.
    pub(crate) async fn within(&self, within: Duration) -> Option<ExitInfo> {
        let mut exit = self.0.clone();
        tokio::time::timeout(within, exit.wait_for(Option::is_some))
            .await
            .ok()
            .and_then(|r| r.ok().and_then(|e| *e))
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        self.start_kill();
    }
}

/// Starts `spec`: in a runtime host when it has an owner and hosts are enabled, else as a
/// direct child.
pub async fn launch(mut spec: LaunchSpec) -> Result<Launched, CoreError> {
    // The hub puts the account's egress policy in the session environment for the driver to
    // read; it is internal and must not reach the vendor CLI, whichever driver launches it.
    spec.env
        .retain(|(key, _)| !key.eq_ignore_ascii_case(EGRESS_ENV));
    // Nothing of the person's own routing, credentials or config directories (cc switch, a
    // shell profile) reaches the CLI: those inherited variables are removed first, and what
    // the account sets in `spec.env` is applied after the removal.
    withhold_inherited(&mut spec, crossagents_core::inherited_account_env_keys());
    crate::process::normalize_direct_proxy_env(&mut spec.env, &mut spec.env_remove);
    crate::process::ensure_cli_path_in_env(&mut spec.env, &spec.program);
    if let Some(owner) = &spec.owner
        && let Some(settings) = host::settings()
    {
        let host_spec = HostSpec {
            id: uuid::Uuid::now_v7().simple().to_string(),
            owner: owner.clone(),
            label: spec.label.clone(),
            program: spec.program.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            env_remove: spec.env_remove.clone(),
        };
        return host::spawn(&settings, host_spec)
            .await
            .map_err(|e| CoreError::Agent(format!("cannot start {}: {e}", spec.label)));
    }
    direct(spec).await
}

/// Adds `inherited` (the person's own routing, credential and config-directory variables, see
/// [`crossagents_core::inherited_account_env_keys`]) to what the CLI is started without. The
/// removal comes before `spec.env` is applied, so what the account sets still wins.
fn withhold_inherited(spec: &mut LaunchSpec, inherited: Vec<String>) {
    for key in inherited {
        if !spec.env_remove.contains(&key) {
            spec.env_remove.push(key);
        }
    }
}

/// Takes over the process a previous hub left for `owner`, if there is one.
pub(crate) async fn adopt(owner: &str) -> Option<Result<Launched, CoreError>> {
    let record = host::claim(owner)?;
    Some(
        host::connect(&record)
            .await
            .map_err(|e| CoreError::Agent(format!("cannot take over {}: {e}", record.label))),
    )
}

struct DirectKiller(Arc<Notify>);

impl Killer for DirectKiller {
    fn kill(&self) {
        self.0.notify_one();
    }
}

async fn direct(mut spec: LaunchSpec) -> Result<Launched, CoreError> {
    crate::socks5_bridge::rewrite_proxy_env(&mut spec.env).await?;
    #[cfg(windows)]
    {
        match crate::conpty::spawn(&spec) {
            Ok(launched) => {
                notify_system_host(&spec, &launched);
                return Ok(launched);
            }
            Err(err) => {
                tracing::debug!(
                    %err,
                    program = %spec.program.display(),
                    "hidden ConPTY unavailable; falling back to CREATE_NO_WINDOW"
                );
            }
        }
    }
    let mut command = Command::new(&spec.program);
    command.args(&spec.args).current_dir(&spec.cwd);
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    crate::process::apply_env_with_proxy_overrides(&mut command, &spec.env);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_console(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| CoreError::Agent(format!("cannot start {}: {e}", spec.program.display())))?;
    let pid = child.id();
    // The tree goes with the hub. Assigned right after the start: an agent does not start
    // children before reading its first input.
    let job = pid.and_then(|pid| {
        let job = Job::new().ok()?;
        match job.assign(pid) {
            Ok(()) => Some(job),
            Err(err) => {
                tracing::debug!(%err, "agent process runs outside a job object");
                None
            }
        }
    });
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.start_kill();
        let _ = child.wait().await;
        return Err(CoreError::Agent(format!(
            "cannot capture stdio for {}",
            spec.program.display()
        )));
    };
    let stderr = StderrTail::spawn(stderr);
    let (exit_tx, exit_rx) = watch::channel(None);
    let kill = Arc::new(Notify::new());
    let killed = Arc::new(AtomicBool::new(false));
    tokio::spawn({
        let kill = kill.clone();
        async move {
            let _job = job;
            let status = tokio::select! {
                status = child.wait() => status,
                _ = kill.notified() => {
                    killed.store(true, Ordering::SeqCst);
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            let code = status.ok().and_then(|s| s.code());
            let _ = exit_tx.send(Some(ExitInfo::from_code(
                code,
                killed.load(Ordering::SeqCst),
            )));
        }
    });
    let launched = Launched {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr,
        process: ProcessHandle::new(pid, None, exit_rx, Arc::new(DirectKiller(kill))),
    };
    notify_system_host(&spec, &launched);
    Ok(launched)
}

#[cfg(test)]
mod tests {
    #[test]
    fn inherited_routing_credentials_and_config_dirs_are_withheld_and_the_accounts_own_stay() {
        let inherited = crossagents_core::account_env_keys_among(
            [
                "PATH",
                "HOME",
                "ANTHROPIC_BASE_URL",
                "anthropic_auth_token",
                "ANTHROPIC_API_KEY",
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "OPENAI_API_KEY",
                "OPENAI_BASE_URL",
                "CODEX_HOME",
                "QODER_CONFIG_DIR",
                "QODER_PERSONAL_ACCESS_TOKEN",
                "HTTPS_PROXY",
            ]
            .map(str::to_owned),
        );
        let mut spec = LaunchSpec {
            env: vec![
                ("CLAUDE_CONFIG_DIR".to_owned(), "/accounts/a".to_owned()),
                ("ANTHROPIC_BASE_URL".to_owned(), "https://relay.example.com".to_owned()),
                ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:1".to_owned()),
            ],
            env_remove: vec!["ALREADY".to_owned()],
            ..LaunchSpec::default()
        };
        withhold_inherited(&mut spec, inherited);
        for key in [
            "ANTHROPIC_BASE_URL",
            "anthropic_auth_token",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CODEX_HOME",
            "QODER_CONFIG_DIR",
            "QODER_PERSONAL_ACCESS_TOKEN",
        ] {
            assert!(spec.env_remove.iter().any(|k| k == key), "{key} not withheld");
        }
        // Proxy handling is its own business, and `PATH`/`HOME` are the person's to keep.
        for key in ["PATH", "HOME", "HTTPS_PROXY"] {
            assert!(!spec.env_remove.iter().any(|k| k == key), "{key} withheld");
        }
        assert!(spec.env_remove.contains(&"ALREADY".to_owned()));
        // The account's own values are applied after the removal, so they still reach the CLI.
        assert_eq!(spec.env.len(), 3);
        assert!(spec.env.contains(&("CLAUDE_CONFIG_DIR".to_owned(), "/accounts/a".to_owned())));
    }

    #[tokio::test]
    async fn what_the_account_sets_survives_the_removal_of_the_same_name() {
        let (program, args) = if cfg!(windows) {
            ("powershell", vec!["-NoProfile".to_owned(), "-Command".to_owned(), "[Console]::Out.WriteLine($env:CLAUDE_CONFIG_DIR)".to_owned()])
        } else {
            ("sh", vec!["-c".to_owned(), "echo \"$CLAUDE_CONFIG_DIR\"".to_owned()])
        };
        let mut spec = LaunchSpec {
            program: crate::process::resolve_program(program),
            args,
            cwd: std::env::temp_dir(),
            env: vec![("CLAUDE_CONFIG_DIR".to_owned(), "/accounts/own".to_owned())],
            label: "probe".into(),
            ..LaunchSpec::default()
        };
        // As if the person's shell had it too.
        withhold_inherited(&mut spec, vec!["CLAUDE_CONFIG_DIR".to_owned()]);
        let Launched { mut stdout, process, .. } = launch(spec).await.unwrap();
        let mut out = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut stdout, &mut out).await.unwrap();
        process.wait().await;
        assert_eq!(out.trim(), "/accounts/own");
    }

    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn echo_spec() -> LaunchSpec {
        // A line in, the same line out; exits with code 3 when stdin closes.
        let (program, args) = if cfg!(windows) {
            (
                "powershell",
                vec![
                    "-NoProfile".to_owned(),
                    "-Command".to_owned(),
                    "$l = [Console]::In.ReadLine(); [Console]::Out.WriteLine($l); [Console]::Out.Flush(); $null = [Console]::In.ReadToEnd(); exit 3".to_owned(),
                ],
            )
        } else {
            (
                "sh",
                vec![
                    "-c".to_owned(),
                    "read l; echo \"$l\"; cat >/dev/null; exit 3".to_owned(),
                ],
            )
        };
        LaunchSpec {
            program: crate::process::resolve_program(program),
            args,
            cwd: std::env::temp_dir(),
            label: "echo".into(),
            ..LaunchSpec::default()
        }
    }

    #[tokio::test]
    async fn direct_children_report_how_they_ended() {
        let Launched {
            mut stdin,
            stdout,
            process,
            ..
        } = launch(echo_spec()).await.unwrap();
        stdin.write_all(b"hello\n").await.unwrap();
        stdin.flush().await.unwrap();
        let mut lines = BufReader::new(stdout).lines();
        assert_eq!(lines.next_line().await.unwrap().unwrap().trim(), "hello");
        drop(stdin);
        let exit = process.exit_within(Duration::from_secs(20)).await.unwrap();
        assert_eq!(exit, ExitInfo::from_code(Some(3), false));
        assert_eq!(exit.cause, ExitCause::Crashed);

        let launched = launch(echo_spec()).await.unwrap();
        launched.process.start_kill();
        let exit = launched
            .process
            .exit_within(Duration::from_secs(20))
            .await
            .unwrap();
        assert_eq!(exit.cause, ExitCause::Killed);
    }

    #[tokio::test]
    async fn the_internal_egress_policy_does_not_reach_the_cli() {
        let (program, args) = if cfg!(windows) {
            (
                "powershell",
                vec![
                    "-NoProfile".to_owned(),
                    "-Command".to_owned(),
                    "[Console]::Out.WriteLine($env:CROSSAGENTS_EGRESS_POLICY); [Console]::Out.WriteLine($env:KEEP_ME)".to_owned(),
                ],
            )
        } else {
            (
                "sh",
                vec![
                    "-c".to_owned(),
                    "printf '%s\\n' \"$CROSSAGENTS_EGRESS_POLICY\"; printf '%s\\n' \"$KEEP_ME\""
                        .to_owned(),
                ],
            )
        };
        let spec = LaunchSpec {
            program: crate::process::resolve_program(program),
            args,
            cwd: std::env::temp_dir(),
            env: vec![
                (EGRESS_ENV.to_owned(), "allow_direct".to_owned()),
                ("KEEP_ME".to_owned(), "yes".to_owned()),
            ],
            label: "env".into(),
            ..LaunchSpec::default()
        };
        let Launched {
            stdout,
            stdin,
            process,
            ..
        } = launch(spec).await.unwrap();
        drop(stdin);
        let mut lines = BufReader::new(stdout).lines();
        assert_eq!(
            lines.next_line().await.unwrap().unwrap_or_default().trim(),
            "",
            "the internal policy variable reached the CLI"
        );
        assert_eq!(
            lines.next_line().await.unwrap().unwrap_or_default().trim(),
            "yes"
        );
        process.start_kill();
        let _ = process.exit_within(Duration::from_secs(20)).await;
    }

    #[test]
    fn mixed_case_empty_proxy_override_clears_proxy_and_sets_direct_markers() {
        assert!(crate::process::is_proxy_env_key("Http_Proxy"));
        assert!(crate::process::is_proxy_env_key("hTtPs_PrOxY"));
        assert!(crate::process::is_proxy_env_key("All_Proxy"));
        assert!(!crate::process::is_proxy_env_key("NO_PROXY"));

        let mut env = vec![
            ("Http_Proxy".to_owned(), "http://127.0.0.1:7890".to_owned()),
            ("HTTP_PROXY".to_owned(), String::new()),
            ("NO_PROXY".to_owned(), "localhost".to_owned()),
        ];
        let mut env_remove = Vec::new();
        crate::process::normalize_direct_proxy_env(&mut env, &mut env_remove);
        assert!(
            !env.iter()
                .any(|(k, _)| crate::process::is_proxy_env_key(k)),
            "proxy keys must be removed: {env:?}"
        );
        assert!(env.contains(&("no_proxy".to_owned(), "*".to_owned())));
        assert!(env.contains(&("NO_PROXY".to_owned(), "*".to_owned())));
        for key in [
            "Http_Proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "https_proxy",
            "http_proxy",
            "all_proxy",
        ] {
            assert!(
                env_remove.iter().any(|k| k == key),
                "missing {key} in env_remove: {env_remove:?}"
            );
        }

        // Mixed-case partial empty key does not clear a different active proxy key.
        let mut partial = vec![
            ("Http_Proxy".to_owned(), String::new()),
            ("Https_Proxy".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ];
        let mut partial_remove = Vec::new();
        crate::process::normalize_direct_proxy_env(&mut partial, &mut partial_remove);
        assert!(
            partial
                .iter()
                .any(|(k, v)| k == "Https_Proxy" && v == "http://127.0.0.1:7890")
        );
        assert!(partial_remove.is_empty());
    }

    #[tokio::test]
    async fn launch_clears_mixed_case_empty_proxy_override() {
        let (program, args) = if cfg!(windows) {
            (
                "powershell",
                vec![
                    "-NoProfile".to_owned(),
                    "-Command".to_owned(),
                    "[Console]::Out.WriteLine(\"$($env:Http_Proxy)|$($env:NO_PROXY)\")"
                        .to_owned(),
                ],
            )
        } else {
            (
                "sh",
                vec![
                    "-c".to_owned(),
                    "printf '%s|%s\\n' \"${Http_Proxy-unset}\" \"$NO_PROXY\"".to_owned(),
                ],
            )
        };
        let spec = LaunchSpec {
            program: crate::process::resolve_program(program),
            args,
            cwd: std::env::temp_dir(),
            env: vec![("Http_Proxy".to_owned(), String::new())],
            label: "mixed-case-direct".into(),
            ..LaunchSpec::default()
        };
        let Launched {
            stdout,
            stdin,
            process,
            ..
        } = launch(spec).await.unwrap();
        drop(stdin);
        let mut lines = BufReader::new(stdout).lines();
        let line = lines.next_line().await.unwrap().unwrap_or_default();
        let expected = if cfg!(windows) { "|*" } else { "unset|*" };
        assert_eq!(line.trim(), expected);
        process.start_kill();
        let _ = process.exit_within(Duration::from_secs(20)).await;
    }
}
