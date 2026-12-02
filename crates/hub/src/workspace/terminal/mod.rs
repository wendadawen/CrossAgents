//! The person's terminals: a shell in a PTY on the machine the hub runs on, for the GUI to show.
//! They run as the system user, outside any agent's sandbox, and what they print never reaches a
//! model: nothing but `api_terminal` reads it.
//!
//! A terminal outlives its window. Closing one or losing the connection only detaches; only an
//! explicit close ends it, or the hub stopping, or being left alone and idle for
//! [`Terminals::idle`] (never while something runs in it). A window coming back gets the screen as
//! it is now, from a `vt100` copy of it: a tail of raw bytes could start inside an escape sequence
//! and would replay modes long since left. The newest connection is the one that types; others
//! watch until they take over.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use crossagents_api_types::{CreateTerminalRequest, TerminalFrame, TerminalInfo, TerminalTier};
use crossagents_core::CoreError;
use crossagents_core::process::Job;
use portable_pty::{ChildKiller, MasterPty};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

mod pty;

use pty::{Piece, check_size, default_shell, pty_size, snapshot_of, spawn, split_cursor_queries};

/// How many running user terminals the hub keeps at once. Finished ones do not count.
pub(crate) const MAX_TERMINALS: usize = 16;
/// How many running managed (`agent` / `system`) terminals the hub keeps at once.
pub(crate) const MAX_MANAGED_TERMINALS: usize = 64;
pub(crate) const MAX_COLS: u16 = 500;
pub(crate) const MAX_ROWS: u16 = 200;
pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024;
/// How long a shell's exit waits for the last of its output.
const DRAIN: Duration = Duration::from_secs(2);
pub(crate) const DEFAULT_IDLE: Duration = Duration::from_secs(2 * 60 * 60);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn not_found(id: &str) -> CoreError {
    CoreError::NotFound {
        kind: "terminal",
        id: id.into(),
    }
}

/// What a connection reads first, and how it stays in step: anything `live` delivers is not in
/// `snapshot`.
pub(crate) struct Attached {
    pub terminal: Arc<Terminal>,
    pub snapshot: TerminalFrame,
    pub live: broadcast::Receiver<TerminalFrame>,
    /// Set if the shell has already finished: the connection ends after the snapshot.
    pub exit: Option<TerminalFrame>,
    pub guard: AttachGuard,
}

/// Counts a connection for as long as it lasts.
pub(crate) struct AttachGuard(Arc<Terminal>);

impl Drop for AttachGuard {
    fn drop(&mut self) {
        self.0.attached.fetch_sub(1, Ordering::SeqCst);
        *lock(&self.0.touched) = Instant::now();
    }
}

struct Screen {
    parser: vt100::Parser,
    /// `Some` once the shell has finished; its code if it had one.
    exit: Option<Option<i32>>,
}

struct Input {
    writer: Option<Box<dyn Write + Send>>,
    /// The connection that types.
    owner: Option<String>,
    /// The last batch it sent, so a batch sent twice is typed once.
    last_seq: u32,
}

pub(crate) struct Terminal {
    id: String,
    tier: TerminalTier,
    owner_agent: Option<String>,
    device_id: Option<String>,
    project: Option<String>,
    cwd: PathBuf,
    shell: String,
    created_at: DateTime<Utc>,
    #[cfg_attr(windows, allow(dead_code))]
    pid: Option<u32>,
    screen: Mutex<Screen>,
    tx: broadcast::Sender<TerminalFrame>,
    input: Mutex<Input>,
    /// Dropped when the shell finishes, which closes the PTY.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The shell's process tree where the system has jobs: it ends with the hub, however that goes.
    job: Option<Job>,
    attached: AtomicUsize,
    /// The last output, input or detach.
    touched: Mutex<Instant>,
}

impl Terminal {
    fn info(&self) -> TerminalInfo {
        let screen = lock(&self.screen);
        let (rows, cols) = screen.parser.screen().size();
        TerminalInfo {
            id: self.id.clone(),
            tier: self.tier,
            owner_agent: self.owner_agent.clone(),
            project: self.project.clone(),
            cwd: self.cwd.display().to_string(),
            shell: self.shell.clone(),
            cols: cols.get(),
            rows: rows.get(),
            created_at: self.created_at,
            exited: screen.exit.is_some(),
            exit_code: screen.exit.flatten(),
            connections: u32::try_from(self.attached.load(Ordering::SeqCst)).unwrap_or(u32::MAX),
        }
    }

    fn finished(&self) -> bool {
        lock(&self.screen).exit.is_some()
    }

    fn kill(&self) {
        if let Err(err) = lock(&self.killer).kill() {
            tracing::debug!(error = %err, terminal = self.id, "cannot kill the shell; it may have finished");
        }
        if let Some(job) = &self.job
            && let Err(err) = job.terminate()
        {
            tracing::debug!(error = %err, terminal = self.id, "cannot end the shell's job");
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // The PTY made the shell a group leader: this takes what it started along.
            crossagents_core::process::kill_group(pid);
        }
    }

    /// Whether something other than the shell itself is running. When it cannot be told, yes:
    /// wrongly keeping a terminal costs little, wrongly ending a build does not.
    fn busy(&self) -> bool {
        #[cfg(windows)]
        {
            self.job
                .as_ref()
                .is_none_or(|job| job.active_processes().map_or(true, |n| n > 1))
        }
        #[cfg(unix)]
        {
            let master = lock(&self.master);
            match (
                master.as_ref().and_then(|m| m.process_group_leader()),
                self.pid,
            ) {
                (Some(leader), Some(pid)) => u32::try_from(leader).ok() != Some(pid),
                _ => true,
            }
        }
    }

    fn reclaimable(&self, idle: Duration) -> bool {
        if self.attached.load(Ordering::SeqCst) > 0 || lock(&self.touched).elapsed() < idle {
            return false;
        }
        self.finished() || !self.busy()
    }

    /// Reads the PTY into the screen and out to every connection, until it closes. `replies` gets
    /// what the screen itself answers.
    fn pump(&self, mut reader: Box<dyn Read + Send>, replies: &std::sync::mpsc::Sender<String>) {
        let mut buf = vec![0u8; 16 * 1024];
        let mut held = Vec::new();
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            let mut screen = lock(&self.screen);
            for piece in split_cursor_queries(&mut held, &buf[..n]) {
                match piece {
                    Piece::Output(bytes) => {
                        screen.parser.process(&bytes);
                        // No receivers is fine: nobody is watching.
                        let _ = self.tx.send(TerminalFrame::Output {
                            data: STANDARD.encode(&bytes),
                        });
                    }
                    Piece::CursorQuery => {
                        let (row, col) = screen.parser.screen().cursor_position();
                        let _ = replies.send(format!("\x1b[{};{}R", row + 1, col + 1));
                    }
                }
            }
            drop(screen);
            *lock(&self.touched) = Instant::now();
        }
    }

    /// Answers on its own thread: `pump` must keep reading whatever typing is stuck on, or a shell
    /// blocked printing would never get back to reading what is typed.
    fn answer(&self, replies: &std::sync::mpsc::Receiver<String>) {
        while let Ok(reply) = replies.recv() {
            let mut input = lock(&self.input);
            let Some(writer) = input.writer.as_mut() else {
                return;
            };
            if writer
                .write_all(reply.as_bytes())
                .and_then(|()| writer.flush())
                .is_err()
            {
                return;
            }
        }
    }

    /// The shell finished: closes the PTY, lets the output drain and tells everyone.
    fn finish(&self, code: Option<i32>, drained: &std::sync::mpsc::Receiver<()>) {
        // Whatever it left behind goes too; a window keeps what was printed.
        if let Some(job) = &self.job {
            let _ = job.terminate();
        }
        drop(lock(&self.master).take());
        lock(&self.input).writer = None;
        let _ = drained.recv_timeout(DRAIN);
        let mut screen = lock(&self.screen);
        screen.exit = Some(code);
        let _ = self.tx.send(TerminalFrame::Exit { code });
    }
}

/// A system-tier CLI host (e.g. hidden ConPTY running `agy` / `codex`) registered by the local
/// node's driver launcher.
struct SystemHost {
    id: String,
    label: String,
    cwd: PathBuf,
    owner_agent: Option<String>,
    created_at: DateTime<Utc>,
    killer: Arc<dyn Fn() + Send + Sync>,
}

impl SystemHost {
    fn info(&self) -> TerminalInfo {
        TerminalInfo {
            id: self.id.clone(),
            tier: TerminalTier::System,
            owner_agent: self.owner_agent.clone(),
            project: None,
            cwd: self.cwd.display().to_string(),
            shell: self.label.clone(),
            cols: 120,
            rows: 30,
            created_at: self.created_at,
            exited: false,
            exit_code: None,
            connections: 0,
        }
    }
}

/// The terminals of this hub (this node's interactive `user`/`agent` PTYs and `system` CLI hosts).
pub(crate) struct Terminals {
    map: Mutex<HashMap<String, Arc<Terminal>>>,
    system_hosts: Mutex<HashMap<String, Arc<SystemHost>>>,
    shell: Option<Vec<String>>,
    idle: Duration,
}

impl Terminals {
    /// `shell`: the command to start (`[hub] terminal_shell`), else the system's usual one.
    pub(crate) fn new(shell: Option<Vec<String>>, idle: Duration) -> Arc<Self> {
        Arc::new(Self {
            map: Mutex::new(HashMap::new()),
            system_hosts: Mutex::new(HashMap::new()),
            shell,
            idle,
        })
    }

    /// Reclaims what was left alone, until `shutdown`.
    pub(crate) fn start_reclaiming(self: &Arc<Self>, shutdown: CancellationToken) {
        let terminals = self.clone();
        let every = (self.idle / 4).clamp(Duration::from_millis(100), Duration::from_secs(60));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => return,
                    () = tokio::time::sleep(every) => {}
                }
                let all = terminals.clone();
                let swept = tokio::task::spawn_blocking(move || all.reclaim()).await;
                if let Err(err) = swept {
                    tracing::warn!(error = %err, "terminal reclaim failed");
                }
            }
        });
    }

    fn reclaim(&self) {
        let gone: Vec<_> = {
            let mut map = lock(&self.map);
            let ids: Vec<_> = map
                .values()
                .filter(|t| t.reclaimable(self.idle))
                .map(|t| t.id.clone())
                .collect();
            ids.iter().filter_map(|id| map.remove(id)).collect()
        };
        for terminal in gone {
            tracing::info!(terminal = terminal.id, "reclaiming a terminal left alone");
            terminal.kill();
        }
    }

    #[cfg(test)]
    pub(crate) fn list(&self) -> Vec<TerminalInfo> {
        self.list_filtered(None, false)
    }

    pub(crate) fn list_filtered(&self, tier: Option<TerminalTier>, include_system: bool) -> Vec<TerminalInfo> {
        let mut all: Vec<_> = lock(&self.map)
            .values()
            .filter(|t| match tier {
                Some(wanted) => t.tier == wanted,
                None => include_system || t.tier != TerminalTier::System,
            })
            .map(|t| t.info())
            .collect();
        if tier == Some(TerminalTier::System) || (tier.is_none() && include_system) {
            all.extend(lock(&self.system_hosts).values().map(|h| h.info()));
        }
        all.sort_by_key(|t| t.created_at);
        all
    }

    fn get(&self, id: &str) -> Result<Arc<Terminal>, CoreError> {
        lock(&self.map)
            .get(id)
            .cloned()
            .ok_or_else(|| not_found(id))
    }

    /// Starts a shell. Blocking: this may search the `PATH` and start a process.
    pub(crate) fn create(
        &self,
        req: &CreateTerminalRequest,
        owner: Option<(String, CancellationToken)>,
    ) -> Result<TerminalInfo, CoreError> {
        check_size(req.cols, req.rows)?;
        let cwd = Path::new(&req.cwd);
        if !cwd.is_dir() {
            return Err(CoreError::Unsupported(format!(
                "not a directory: {}",
                req.cwd
            )));
        }
        let tier = req.tier.unwrap_or_default();
        let (running, limit) = {
            let map = lock(&self.map);
            match tier {
                TerminalTier::User => (
                    map.values()
                        .filter(|t| !t.finished() && t.tier == TerminalTier::User)
                        .count(),
                    MAX_TERMINALS,
                ),
                TerminalTier::Agent | TerminalTier::System => (
                    map.values()
                        .filter(|t| !t.finished() && t.tier != TerminalTier::User)
                        .count(),
                    MAX_MANAGED_TERMINALS,
                ),
            }
        };
        if running >= limit {
            return Err(CoreError::Conflict(format!(
                "{limit} terminals are already running; close one first"
            )));
        }
        let command = self.shell.clone().unwrap_or_else(default_shell);
        let terminal = spawn(&command, cwd, req, owner.as_ref().map(|(id, _)| id.clone()))
            .map_err(|err| {
                CoreError::Agent(format!("cannot start {}: {err:#}", command.join(" ")))
            })?;
        let info = terminal.info();
        let mut map = lock(&self.map);
        if owner
            .as_ref()
            .is_some_and(|(_, cancel)| cancel.is_cancelled())
        {
            terminal.kill();
            return Err(CoreError::Conflict("device revoked".into()));
        }
        map.insert(terminal.id.clone(), terminal);
        Ok(info)
    }

    /// A new connection reads this terminal. It types from now on, unless it already did.
    /// Blocking: a batch being typed holds the input.
    pub(crate) fn attach(&self, id: &str, connection: &str) -> Result<Attached, CoreError> {
        let terminal = self.get(id)?;
        terminal.attached.fetch_add(1, Ordering::SeqCst);
        let guard = AttachGuard(terminal.clone());
        self.take_input(&terminal, connection);
        // Under the screen's lock nothing is parsed: what `live` delivers follows the snapshot.
        let mut screen = lock(&terminal.screen);
        let snapshot = snapshot_of(&mut screen.parser);
        let live = terminal.tx.subscribe();
        let exit = screen.exit.map(|code| TerminalFrame::Exit { code });
        drop(screen);
        Ok(Attached {
            terminal: terminal.clone(),
            snapshot,
            live,
            exit,
            guard,
        })
    }

    /// The screen anew, for a connection that fell behind.
    pub(crate) fn resnapshot(terminal: &Terminal) -> TerminalFrame {
        snapshot_of(&mut lock(&terminal.screen).parser)
    }

    fn take_input(&self, terminal: &Terminal, connection: &str) {
        let mut input = lock(&terminal.input);
        if input.owner.as_deref() == Some(connection) {
            return;
        }
        input.owner = Some(connection.into());
        input.last_seq = 0;
        let _ = terminal.tx.send(TerminalFrame::Writer {
            connection: connection.into(),
        });
    }

    /// "接管输入": `connection` types from now on. Blocking, like `attach`.
    pub(crate) fn takeover(&self, id: &str, connection: &str) -> Result<(), CoreError> {
        let terminal = self.get(id)?;
        self.take_input(&terminal, connection);
        Ok(())
    }

    /// Types a batch. A batch whose `seq` was already typed is not typed again; one from a
    /// connection that no longer types is refused, and stays untyped for good: the person saw it
    /// was not accepted, and replaying keys later could run something they no longer mean.
    /// Blocking: a shell not reading fills the PTY's buffer.
    pub(crate) fn input(
        &self,
        id: &str,
        connection: &str,
        seq: u32,
        data: &str,
    ) -> Result<u32, CoreError> {
        if data.len() > MAX_INPUT_BYTES {
            return Err(CoreError::Unsupported(format!(
                "input over {MAX_INPUT_BYTES} bytes"
            )));
        }
        let terminal = self.get(id)?;
        let mut input = lock(&terminal.input);
        if input.owner.as_deref() != Some(connection) {
            return Err(CoreError::Conflict(
                "another window is typing in this terminal".into(),
            ));
        }
        if seq <= input.last_seq {
            return Ok(input.last_seq);
        }
        let Some(writer) = input.writer.as_mut() else {
            return Err(CoreError::Conflict("the shell has finished".into()));
        };
        writer
            .write_all(data.as_bytes())
            .and_then(|()| writer.flush())
            .map_err(|err| CoreError::Conflict(format!("cannot write to the shell: {err}")))?;
        input.last_seq = seq;
        drop(input);
        *lock(&terminal.touched) = Instant::now();
        Ok(seq)
    }

    /// Only the connection that types sets the size: its window is the one being used.
    pub(crate) fn resize(
        &self,
        id: &str,
        connection: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), CoreError> {
        check_size(cols, rows)?;
        let terminal = self.get(id)?;
        if lock(&terminal.input).owner.as_deref() != Some(connection) {
            return Err(CoreError::Conflict(
                "another window is typing in this terminal".into(),
            ));
        }
        if let Some(master) = lock(&terminal.master).as_ref() {
            master
                .resize(pty_size(cols, rows))
                .map_err(|err| CoreError::Conflict(format!("cannot resize: {err}")))?;
        }
        let (Some(rows), Some(cols)) = (NonZeroU16::new(rows), NonZeroU16::new(cols)) else {
            return Ok(());
        };
        lock(&terminal.screen).parser.set_size(rows, cols);
        Ok(())
    }

    /// Ends a terminal and forgets it: the × on its tab.
    pub(crate) fn close(&self, id: &str) -> Result<(), CoreError> {
        if let Some(terminal) = lock(&self.map).remove(id) {
            terminal.kill();
            return Ok(());
        }
        if let Some(host) = lock(&self.system_hosts).remove(id) {
            (host.killer)();
            return Ok(());
        }
        Err(not_found(id))
    }

    pub(crate) fn close_device(&self, id: &str) {
        let mut map = lock(&self.map);
        let ids: Vec<_> = map
            .iter()
            .filter(|(_, t)| t.device_id.as_deref() == Some(id))
            .map(|(id, _)| id.clone())
            .collect();
        let terminals: Vec<_> = ids.iter().filter_map(|id| map.remove(id)).collect();
        drop(map);
        for terminal in terminals {
            terminal.kill();
        }
    }

    /// The hub is stopping: terminals do not outlive it.
    pub(crate) fn stop_all(&self) {
        let all: Vec<_> = lock(&self.map).drain().map(|(_, t)| t).collect();
        for terminal in all {
            terminal.kill();
        }
        // The CLIs launched in this process are told to the newest hub's terminals, whichever
        // hub started them. Only when this is the process's one hub are they surely its own;
        // with several (tests run hubs side by side) each hub's runtime ends its own sessions,
        // and killing here would end another hub's agent mid-start.
        let me = std::ptr::from_ref(self).cast::<()>();
        let sole = crossagents_drivers::launch::sole_system_host_observer(me);
        crossagents_drivers::launch::remove_system_host_observer(me);
        let hosts: Vec<_> = lock(&self.system_hosts).drain().map(|(_, h)| h).collect();
        if sole {
            for host in hosts {
                (host.killer)();
            }
        }
    }
}

impl crossagents_drivers::launch::SystemHostObserver for Terminals {
    fn started(
        &self,
        info: crossagents_drivers::launch::SystemHostInfo,
        killer: Arc<dyn Fn() + Send + Sync>,
    ) {
        let host = Arc::new(SystemHost {
            id: info.id.clone(),
            label: info.label,
            cwd: info.cwd,
            owner_agent: info.owner_agent,
            created_at: Utc::now(),
            killer,
        });
        lock(&self.system_hosts).insert(info.id, host);
    }

    fn exited(&self, id: &str, _code: Option<i32>) {
        lock(&self.system_hosts).remove(id);
    }
}

#[cfg(test)]
mod tests;
