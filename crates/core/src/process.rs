//! Child processes: without a console window, and as whole trees.
//!
//! The hub runs detached, without a console of its own. On Windows every console program it
//! starts (git, cmd, reg, a login tool) would then open a new console window that flashes on
//! the user's screen. `no_window` starts them without one; elsewhere it does nothing.
//!
//! [`spawn_tree`] starts a command so that it and everything it starts can be ended together
//! ([`Tree`]): killing a shell alone leaves its children running.

mod job;

pub use job::Job;
#[cfg(unix)]
pub use job::kill_group;

use std::ffi::{OsStr, OsString};
use std::io;
use std::sync::OnceLock;

/// Resolves `git` to the real binary on Windows.
///
/// Git for Windows puts a small wrapper (`...\cmd\git.exe`) on `PATH` that spawns the real
/// `...\mingw64\bin\git.exe` without `CREATE_NO_WINDOW`. When a detached process without a
/// console runs that wrapper with `CREATE_NO_WINDOW`, Windows opens a brief visible `conhost.exe`
/// window for the child `mingw64\bin\git.exe`. Bypassing the wrapper stops the flash and saves an
/// extra process spawn on every git command.
pub fn git_program() -> &'static OsStr {
    static GIT: OnceLock<OsString> = OnceLock::new();
    GIT.get_or_init(resolve_git_program).as_os_str()
}

#[cfg(windows)]
fn resolve_git_program() -> OsString {
    use std::path::PathBuf;
    let Some(path) = std::env::var_os("PATH") else {
        return OsString::from("git");
    };
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git.exe");
        if candidate.is_file() {
            return unwrap_git_wrapper(candidate).into_os_string();
        }
    }
    PathBuf::from("git").into_os_string()
}

#[cfg(windows)]
fn unwrap_git_wrapper(candidate: std::path::PathBuf) -> std::path::PathBuf {
    let Some(dir) = candidate.parent() else {
        return candidate;
    };
    let is_cmd_dir = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("cmd"));
    if !is_cmd_dir {
        return candidate;
    }
    let Some(root) = dir.parent() else {
        return candidate;
    };
    for subdir in ["mingw64", "clangarm64", "mingw32"] {
        let real = root.join(subdir).join("bin").join("git.exe");
        if real.is_file() {
            return real;
        }
    }
    candidate
}

#[cfg(not(windows))]
fn resolve_git_program() -> OsString {
    OsString::from("git")
}

/// Lets programs started from now on stop on Ctrl+C. A process started in a new process group,
/// as a detached hub is, ignores it, and its children inherit that: a person's `ping -t` in a
/// terminal could then not be stopped. Harmless to the hub itself: it has its own handler, and
/// mostly no console.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn children_stop_on_ctrl_c() {
    // SAFETY: a plain Win32 call with no pointers: a null handler means "the default one".
    let ok = unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
    if ok == 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "cannot restore Ctrl+C for children");
    }
}

#[cfg(not(windows))]
pub fn children_stop_on_ctrl_c() {}

/// Starts the command without a console window (Windows' `CREATE_NO_WINDOW`).
pub trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_SUSPENDED: u32 = 0x0000_0004;

impl NoWindow for std::process::Command {
    #[cfg(windows)]
    fn no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(CREATE_NO_WINDOW)
    }

    #[cfg(not(windows))]
    fn no_window(&mut self) -> &mut Self {
        self
    }
}

impl NoWindow for tokio::process::Command {
    #[cfg(windows)]
    fn no_window(&mut self) -> &mut Self {
        self.creation_flags(CREATE_NO_WINDOW)
    }

    #[cfg(not(windows))]
    fn no_window(&mut self) -> &mut Self {
        self
    }
}

/// A started command's process tree. Dropping it, or [`Tree::kill`], ends every process in
/// it that is still running, the command's own process included.
///
/// On Windows that is a [`Job`]; elsewhere the command leads its own process group.
pub struct Tree {
    #[cfg(windows)]
    job: Option<Job>,
    #[cfg(windows)]
    job_name: Option<String>,
    #[cfg(unix)]
    group: Option<u32>,
    pid: Option<u32>,
}

impl Tree {
    /// The root process's PID, if it could be read.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Whether this tree still has a real supervision handle or group.
    pub(crate) fn is_supervised(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(unix)]
        {
            self.group.is_some()
        }
        #[cfg(not(any(windows, unix)))]
        {
            false
        }
    }

    /// How many processes in the tree are alive right now.
    ///
    /// Windows counts them in the job. Unix cannot count a process group, so this is `1` while
    /// anything is left in it and `0` once it is gone — enough for [`Tree::is_empty`].
    pub fn active_processes(&self) -> io::Result<u32> {
        #[cfg(windows)]
        {
            match &self.job {
                Some(job) => job.active_processes(),
                None => Ok(0),
            }
        }
        #[cfg(unix)]
        {
            Ok(match self.group {
                Some(group) if job::group_alive(group) => 1,
                _ => 0,
            })
        }
        #[cfg(not(any(windows, unix)))]
        {
            Ok(0)
        }
    }

    /// Whether no process of the tree is left.
    pub fn is_empty(&self) -> io::Result<bool> {
        Ok(self.active_processes()? == 0)
    }

    /// The value written to a holder record: the executor job name on Windows, or the
    /// process group number on Unix.
    pub fn record(&self) -> String {
        #[cfg(windows)]
        {
            self.job_name.clone().unwrap_or_else(|| "job".to_owned())
        }
        #[cfg(unix)]
        {
            self.group
                .map(|group| group.to_string())
                .unwrap_or_else(|| "group".to_owned())
        }
        #[cfg(not(any(windows, unix)))]
        {
            "tree".to_owned()
        }
    }

    /// Ends the tree now.
    pub fn kill(&mut self) {
        #[cfg(windows)]
        drop(self.job.take());
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            job::kill_group(group);
        }
    }

    /// Ends every process in the tree now and keeps watching it: [`Tree::is_empty`] then
    /// says when they are really gone, which [`Tree::kill`] (it lets go of the job or group)
    /// cannot.
    pub fn end(&mut self) {
        if let Err(error) = self.try_end() {
            tracing::warn!(%error, "cannot end the job's processes; closing it instead");
            self.kill();
        }
    }

    /// Requests termination while retaining the handle, so callers can confirm convergence.
    pub(crate) fn try_end(&self) -> io::Result<()> {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate()?;
        }
        #[cfg(unix)]
        if let Some(group) = self.group {
            job::kill_group(group);
        }
        Ok(())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The stage at which a process launch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnStage {
    Prepare,
    Spawn,
    Supervision,
    Publish,
}

/// Whether the command was allowed to run before its launch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnEvidence {
    NotStarted,
    Started { pid: Option<u32> },
    Unknown { pid: Option<u32> },
}

#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct SpawnFailure {
    pub stage: SpawnStage,
    pub evidence: SpawnEvidence,
    #[source]
    pub error: io::Error,
}

impl SpawnFailure {
    pub(crate) fn new(stage: SpawnStage, evidence: SpawnEvidence, error: io::Error) -> Self {
        Self {
            stage,
            evidence,
            error,
        }
    }

    fn spawn(error: io::Error) -> Self {
        Self::new(SpawnStage::Spawn, SpawnEvidence::NotStarted, error)
    }
}

/// Spawns `cmd` as the root of a [`Tree`].
///
/// Windows: the process starts suspended (and without a console window, replacing any
/// creation flags set before), goes in a new job, and only then runs, so nothing it starts
/// can escape the job. Should the job fail, it runs anyway and only it can be killed.
/// Unix: it starts in a new process group; a child that moves to a group of its own
/// (`setsid`, a daemon) escapes it.
pub fn spawn_tree(cmd: &mut tokio::process::Command) -> io::Result<(tokio::process::Child, Tree)> {
    spawn_tree_observed(cmd).map_err(|failure| failure.error)
}

/// The same process launch, with evidence retained on a launch failure.
pub fn spawn_tree_observed(
    cmd: &mut tokio::process::Command,
) -> Result<(tokio::process::Child, Tree), SpawnFailure> {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = cmd.spawn().map_err(SpawnFailure::spawn)?;
        let Some(pid) = child.id() else {
            let _ = child.start_kill();
            return Err(SpawnFailure::new(
                SpawnStage::Supervision,
                SpawnEvidence::Unknown { pid: None },
                io::Error::other("the started process has no pid"),
            ));
        };
        let job = Job::new().and_then(|job| job.assign(pid).map(|()| job));
        if let Err(e) = &job {
            tracing::warn!(
                pid,
                "cannot put the process in a job, its children may outlive it: {e}"
            );
        }
        if let Err(e) = job::resume(pid) {
            let _ = child.start_kill();
            return Err(SpawnFailure::new(
                SpawnStage::Supervision,
                SpawnEvidence::Unknown { pid: Some(pid) },
                e,
            ));
        }
        Ok((
            child,
            Tree {
                job: job.ok(),
                job_name: None,
                pid: Some(pid),
            },
        ))
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
        let child = cmd.spawn().map_err(SpawnFailure::spawn)?;
        let group = child.id();
        Ok((child, Tree { group, pid: group }))
    }
    #[cfg(not(any(windows, unix)))]
    {
        Ok((
            cmd.spawn().map_err(SpawnFailure::spawn)?,
            Tree { pid: None },
        ))
    }
}

/// Spawns `cmd` as the root of a [`Tree`], and **refuses to run it** when there is no tree.
///
/// [`spawn_tree`] warns and runs the command anyway when the platform will not give it a
/// tree; the executor cannot accept that, because "the lock is released once the tree ends"
/// would then be a claim about a process nobody can see. Here a
/// failure to join a job (Windows) or to lead a process group (Unix) ends the process and is
/// returned as an error. Creation flags are replaced just as in [`spawn_tree`].
pub(crate) fn spawn_tree_strict(
    cmd: &mut tokio::process::Command,
    _id: &str,
) -> Result<(tokio::process::Child, Tree), SpawnFailure> {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = cmd.spawn().map_err(SpawnFailure::spawn)?;
        let Some(pid) = child.id() else {
            let _ = child.start_kill();
            return Err(SpawnFailure::new(
                SpawnStage::Supervision,
                SpawnEvidence::Unknown { pid: None },
                io::Error::other("the started process has no pid"),
            ));
        };
        let name = format!("Local\\CrossAgents.Exec.{_id}");
        let job = match Job::named(&name).and_then(|job| job.assign(pid).map(|()| job)) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.start_kill();
                return Err(SpawnFailure::new(
                    SpawnStage::Supervision,
                    SpawnEvidence::NotStarted,
                    io::Error::new(
                        error.kind(),
                        format!("cannot put the process in a job, refusing to run it: {error}"),
                    ),
                ));
            }
        };
        if let Err(error) = job::resume(pid) {
            let _ = child.start_kill();
            return Err(SpawnFailure::new(
                SpawnStage::Supervision,
                SpawnEvidence::Unknown { pid: Some(pid) },
                error,
            ));
        }
        Ok((
            child,
            Tree {
                job: Some(job),
                job_name: Some(name),
                pid: Some(pid),
            },
        ))
    }
    #[cfg(unix)]
    {
        // `process_group(0)` is a `setpgid` before `exec`: when it cannot be done the spawn
        // itself fails, so a child that comes back at all leads its own group.
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(SpawnFailure::spawn)?;
        let Some(group) = child.id() else {
            let _ = child.start_kill();
            return Err(SpawnFailure::new(
                SpawnStage::Supervision,
                SpawnEvidence::Started { pid: None },
                io::Error::other("the started process has no pid"),
            ));
        };
        Ok((
            child,
            Tree {
                group: Some(group),
                pid: Some(group),
            },
        ))
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err(SpawnFailure::new(
            SpawnStage::Supervision,
            SpawnEvidence::NotStarted,
            io::Error::new(
                io::ErrorKind::Unsupported,
                "this platform has no process trees",
            ),
        ))
    }
}

/// Whether this process is in the strict tree whose identity is recorded by the executor.
#[cfg(windows)]
pub(crate) fn in_recorded_tree(record: &str, _root: u32) -> bool {
    job::in_named_job(record)
}

#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn in_recorded_tree(record: &str, root: u32) -> bool {
    // SAFETY: getpgrp only reads this process's group identity.
    let group = unsafe { libc::getpgrp() };
    u32::try_from(group).ok() == Some(root) && record.parse::<u32>().ok() == Some(root)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn in_recorded_tree(_record: &str, _root: u32) -> bool {
    false
}
