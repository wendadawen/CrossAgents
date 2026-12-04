//! Local resource locks: one path, many processes, shared or exclusive.
//!
//!
//!
//! A resource is a path — a build directory, a port's runtime directory — and two requests for
//! the same resource are requests for the same lock, whatever they call it. The lock itself
//! is an OS file lock in one fixed directory, never inside the resource:
//!
//! ```text
//! <locks_dir>/<hash>.lock                 the lock; an empty file, nothing is written in it
//! <locks_dir>/<hash>.holders/<exec>.json  one record per holder
//! ```
//!
//! `<hash>` is the first 32 hex digits of the SHA-256 of the normalized path
//! ([`identity`]). Because the lock file does not live in the resource, `cargo clean` or a
//! script deleting the build directory cannot make the next process lock a different file
//! and run alongside a holder that is still busy.
//!
//! # Taking every lock at once
//!
//! [`acquire`] sorts the requested locks by file name, tries each one without blocking, and
//! as soon as one is busy drops all the ones it took, backs off and starts over. It never
//! holds part of a request while waiting for the rest, so two requests that want the same
//! resources in different orders cannot deadlock — the worst case is both waiting.
//!
//! A lock counts only when it is on the file that is at the path *at that moment*: after
//! locking, `acquire` compares the handle's file identity ([`file_id`]) with the path's
//! ([`path_id`]) and starts over when they differ. Without that, a cleanup deleting the lock
//! file between the open and the lock would leave two processes each holding a "lock" on a
//! different file with the same name.
//!
//! While waiting it calls the `on_wait` callback with one line per report period
//! ([`Request::notice_every`]), naming who holds the lock, from the holder records:
//!
//! ```text
//! waiting for build (C:\…\cargo): held by Kai · cargo test --workspace · since 02:43 (4m 12s)
//! ```
//!
//! When [`Request::timeout`] runs out the call fails with [`ExecError::Timeout`], which says
//! who was holding it and for how long. A CLI should exit with [`EXIT_TEMPFAIL`] (`75`, BSD
//! `EX_TEMPFAIL`) so that "could not get the lock" is not confused with "the command failed".
//!
//! # Releasing
//!
//! [`Held`] owns the locks: dropping it deletes its holder records and releases the locks.
//! [`run`] (and `exec-run` generally) waits for the whole process tree to end before dropping
//! it: see [`spawn`] and [`wait_tree_empty`]. Between `acquire` and starting the command
//! there is no PID to record; [`Held::set_process`] fills it in.
//!
//! # The predecessor check
//!
//! A killed executor loses its lock before the processes in its job are gone
//!. So after taking every lock, `acquire` reads the
//! records of that lock and, if one names a root process that is still running (same PID and
//! creation time), releases the locks and tries again. The record only ever makes a newcomer
//! wait longer; a record of a process that is gone is deleted and ignored. This closes the
//! window L0 measured on Windows. On Unix there is no job to end the killed executor's tree,
//! so the newcomer ends the recorded process group itself (`SIGKILL`, only when the record's
//! root PID, creation time and group still match) and then waits for the root to be gone.
//!
//! # Holder records
//!
//! They only ever make a waiter wait longer, never let it through: the OS lock decides. A
//! record whose process is gone is ignored by [`holders`] and deleted by [`cleanup`].
//!
//! # Nothing here needs the hub
//!
//! The locks are ordinary file locks on the local machine; a CLI run with the hub stopped
//! is excluded from a hub check exactly the same way.
//!
//! # What to call
//!
//! * [`Access`], [`Resource`], [`Request`] — what to lock, in which mode, and how long to wait
//!   (`Request::new` has the defaults: 10 minutes, a report every 10 seconds).
//! * [`acquire`] — take every lock. [`Held`] releases them on drop and records the root
//!   process when a command starts.
//! * [`holders`] — who holds a resource now, for a notice or the run page.
//! * [`cleanup`] — delete old unused lock files and records of gone processes.
//! * [`spawn`], [`wait_tree_empty`], [`run`] — start a supervised process tree and wait for it
//!   to end before releasing the locks.
//! * [`inherited_holds`] — validate a nested request's [`HELD_ENV`] against the current
//!   locked files, owning executor, and supervised process tree.
//! * [`identity`], [`lock_name`], [`lock_path`], [`holders_dir`] — names for display and tests.
//! * [`LockFile`], [`file_id`], [`path_id`], [`LockFile::still_at`] — verify file identity.
//! * [`ExecError`] and [`EXIT_TEMPFAIL`] — how to report that the lock did not come.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

mod holders;
mod lock;
mod outcome;
mod path;
mod run;

#[cfg(test)]
mod tests;

pub use holders::{Cleanup, Holder, cleanup, holders, predecessor_alive};
pub use lock::{FileId, LockFile, file_id, path_id};
pub use outcome::{
    Completion, ExecutionId, ExecutionOutcome, ExecutionPhase, ExecutionReceipt, NotStartedReason,
    RootExit, TreeDisposition, UnknownReason,
};
pub use path::{holders_dir, identity, lock_name, lock_path};
pub use run::{
    HELD_ENV, Inherited, LEFTOVER_GRACE, StopReason, end_tree, finish_observed, inherited_holds,
    run, run_observed, spawn, spawn_observed, stop_observed, wait_tree_empty,
};

/// The explicitly declared resources of a project, as a JSON array in child environments.
pub const RESOURCES_ENV: &str = "CROSSAGENTS_RESOURCES";

/// Absolute path of the Hub's CrossAgents executable in an agent's environment.
pub const EXECUTABLE_ENV: &str = "CROSSAGENTS_EXECUTABLE";

/// The local executor selected by the Hub. Both the launch environment and instructions
/// use this path; it is independent of the configured MCP command or the agent's PATH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executor {
    program: String,
}

impl Executor {
    pub fn new(program: &Path) -> Result<Self, String> {
        if !program.is_absolute() {
            return Err(format!("executor path is not absolute: {}", program.display()));
        }
        let program = program
            .to_str()
            .ok_or_else(|| "executor path cannot be represented in agent instructions".to_owned())?;
        Ok(Self {
            program: program.to_owned(),
        })
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    /// Native argv, including the executable. The caller appends the program and its
    /// arguments after the delimiter; shell quoting belongs to the caller's actual shell.
    pub fn project_argv(&self) -> [&str; 4] {
        [&self.program, "exec", "--all-resources", "--"]
    }
}

/// The resolved execution contract supplied when an agent opens in a working directory.
/// `resources` is absent outside managed worktrees; an empty list is a managed worktree
/// without declared resources. `environment` is the corresponding process environment.
#[derive(Debug, Clone)]
pub struct AgentExecution {
    pub executor: Executor,
    pub resources: Option<Vec<Resource>>,
    pub environment: Vec<(String, String)>,
}

/// Exit code for "could not get the lock in time" (BSD `EX_TEMPFAIL`).
pub const EXIT_TEMPFAIL: i32 = 75;

/// How long `acquire` waits by default: ten minutes, the same as `exec --timeout`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

/// How often `acquire` reports the holder by default.
pub const DEFAULT_NOTICE_EVERY: Duration = Duration::from_secs(10);

/// The first backoff after a failed attempt; it doubles up to [`BACKOFF_MAX`].
const BACKOFF_START: Duration = Duration::from_millis(100);

/// The longest pause between attempts: a lock that frees up is noticed within this.
const BACKOFF_MAX: Duration = Duration::from_secs(2);

/// The shortest pause, so a very small `notice_every` cannot turn into a spin.
const MIN_POLL: Duration = Duration::from_millis(5);

/// How many times in a row `acquire` retries a lock file it cannot open at all (a delete in
/// progress seen on Windows), at 2 ms each.
const UNAVAILABLE_ROUNDS: u32 = 200;

/// How a request wants to use a resource.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Others may hold it at the same time; nothing may hold it exclusively.
    Shared,
    /// Nobody else, in any way.
    #[default]
    Exclusive,
}

impl Access {
    /// The name used in holder records, `CROSSAGENTS_HELD` and `--resource build:shared`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
        }
    }
}

/// One resource a command needs.
#[derive(Clone, Debug)]
pub struct Resource {
    /// The name the caller knows it by (`build`); used in notices and records.
    pub name: String,
    /// The actual path; its [`identity`] is the resource.
    pub path: PathBuf,
    pub access: Access,
}

impl Resource {
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>, access: Access) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            access,
        }
    }
}

/// What one `exec` asks for.
#[derive(Clone, Debug)]
pub struct Request {
    pub resources: Vec<Resource>,
    /// The command line, for the holder records and notices.
    pub command: String,
    /// The agent that asked, if it can be told (`CROSSAGENTS_AGENT`).
    pub agent: Option<String>,
    /// The run this is part of, if any (`CROSSAGENTS_RUN`).
    pub run: Option<String>,
    pub timeout: Duration,
    /// How often to report the holder while waiting.
    pub notice_every: Duration,
}

impl Request {
    /// A request with the default timeout and report period.
    pub fn new(command: impl Into<String>, resources: Vec<Resource>) -> Self {
        Self {
            resources,
            command: command.into(),
            agent: None,
            run: None,
            timeout: DEFAULT_TIMEOUT,
            notice_every: DEFAULT_NOTICE_EVERY,
        }
    }
}

/// Why a request could not be served.
#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    /// The timeout ran out while somebody else held the resource.
    #[error("timed out after {waited_secs:.1}s waiting for {resource} ({path}): {holder}")]
    Timeout {
        resource: String,
        /// The path as the caller gave it.
        path: String,
        waited_secs: f64,
        /// Who held it, and since when — from the holder records.
        holder: String,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The request cannot run inside the outer `exec` it was started from: a resource the outer one does not hold, or an upgrade
    /// from shared to exclusive.
    #[error("{0}")]
    Nesting(String),
}

/// Takes every lock in `req`, or none.
///
/// Returns once all of them are held; until then it reports the holder through `on_wait` and
/// retries with a growing backoff (100 ms up to 2 s, with jitter). It fails with
/// [`ExecError::Timeout`] when `req.timeout` is up.
///
/// The file calls are short system calls (an open and a non-blocking lock attempt); only the
/// pause between attempts is awaited.
pub async fn acquire(
    locks_dir: &Path,
    req: &Request,
    mut on_wait: impl FnMut(&str),
) -> Result<Held, ExecError> {
    let wants = wants(&req.resources);
    std::fs::create_dir_all(locks_dir)?;
    let started = Instant::now();
    let notice_every = req.notice_every.max(MIN_POLL);
    let mut backoff = BACKOFF_START;
    // The first failed attempt reports at once: a person should not wait ten seconds to learn
    // who they are waiting for.
    let mut next_notice = started;
    let mut unavailable = 0u32;
    loop {
        let (waiting, notify) = match try_all(locks_dir, &wants)? {
            Attempt::Taken(taken) => return Held::take(locks_dir, req, taken),
            Attempt::Blocked(blocked) => (blocked.want, true),
            // The lock came free, but the previous holder's tree has not: the record shows
            // its root process is still running. Treat it as held, with the record's name.
            Attempt::Predecessor(want) => (want, true),
            // The lock file was replaced under us; nobody to name, just start over.
            Attempt::Replaced(want) => (want, false),
            // Windows keeps a deleted file's name unusable until its last handle closes, and
            // cleanup holds that handle for the moment it takes to unlink. Retry briefly; a
            // real permission problem still ends as an I/O error, not as a lock timeout.
            Attempt::Unavailable(error) => {
                unavailable += 1;
                if unavailable > UNAVAILABLE_ROUNDS || started.elapsed() >= req.timeout {
                    return Err(error.into());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
                continue;
            }
        };
        unavailable = 0;
        let waited = started.elapsed();
        if waited >= req.timeout {
            return Err(ExecError::Timeout {
                resource: waiting.name.clone(),
                path: waiting.path.display().to_string(),
                waited_secs: waited.as_secs_f64(),
                holder: held_by(locks_dir, &waiting),
            });
        }
        let now = Instant::now();
        if notify && now >= next_notice {
            on_wait(&describe(locks_dir, &waiting));
            next_notice = now + notice_every;
        }
        let pause = backoff
            .min(
                next_notice
                    .saturating_duration_since(Instant::now())
                    .max(MIN_POLL),
            )
            .min(req.timeout.saturating_sub(started.elapsed()))
            .max(MIN_POLL);
        tokio::time::sleep(pause).await;
        backoff = jitter((backoff * 2).min(BACKOFF_MAX));
    }
}

/// Everything `acquire` took: releasing them is dropping it.
pub struct Held {
    exec_id: String,
    locks: Vec<HeldLock>,
}

struct HeldLock {
    want: Want,
    file: lock::LockFile,
    record: PathBuf,
    holder: Holder,
}

/// A held lock: its file name and access.
#[derive(Clone, Debug)]
pub struct LockRef {
    /// The lock file's name, `<hash>.lock`.
    pub name: String,
    pub access: Access,
}

impl Held {
    /// This run's id, the name of its holder records.
    pub fn exec_id(&self) -> &str {
        &self.exec_id
    }

    /// The held locks, in the order they were taken.
    pub fn locks(&self) -> Vec<LockRef> {
        self.locks
            .iter()
            .map(|held| LockRef {
                name: format!("{}.lock", held.want.hash),
                access: held.want.access,
            })
            .collect()
    }

    /// Clears the previous command's tree before launching a new one under these locks.
    fn prepare_process(&self) -> std::io::Result<()> {
        for held in &self.locks {
            held.holder.write(&held.record)?;
        }
        Ok(())
    }

    /// Records the command's root process and its tree, once `exec-run` has started them.
    ///
    /// Until this is called the record names no process, so nobody can check that the holder
    /// is still alive; waiters go on reporting the lock as held, which is the safe direction.
    pub fn set_process(&self, pid: u32, tree: &str) -> std::io::Result<()> {
        let created = holders::created(pid);
        for held in &self.locks {
            let mut holder = held.holder.clone();
            holder.root_pid = Some(pid);
            holder.root_created = created;
            holder.tree = Some(tree.to_owned());
            holder.write(&held.record)?;
        }
        Ok(())
    }

    /// Takes the locks and writes a record for each; on any failure the records already
    /// written are removed and the locks released by dropping the half-built value.
    fn take(
        locks_dir: &Path,
        req: &Request,
        taken: Vec<(Want, lock::LockFile)>,
    ) -> Result<Self, ExecError> {
        let mut held = Self {
            exec_id: uuid::Uuid::now_v7().simple().to_string(),
            locks: Vec::with_capacity(taken.len()),
        };
        for (want, file) in taken {
            let dir = holders_dir(locks_dir, &want.path);
            std::fs::create_dir_all(&dir)?;
            let record = dir.join(format!("{}.json", held.exec_id));
            let holder = Holder {
                exec_id: held.exec_id.clone(),
                resource: want.name.clone(),
                path: identity(&want.path),
                access: want.access,
                command: req.command.clone(),
                agent: req.agent.clone(),
                run: req.run.clone(),
                root_pid: None,
                root_created: None,
                tree: None,
                executor_pid: Some(std::process::id()),
                executor_created: holders::created(std::process::id()),
                lock_file: Some(file.id()?),
                started_at: chrono::Utc::now(),
            };
            file.touch();
            holder.write(&record)?;
            held.locks.push(HeldLock {
                want,
                file,
                record,
                holder,
            });
        }
        Ok(held)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for held in &self.locks {
            // Record first, lock second: the other order would let a newcomer take the lock
            // while a record still claims it is held, which only ever makes people wait.
            let _ = std::fs::remove_file(&held.record);
            if let Some(dir) = held.record.parent() {
                // Fails while other holders are still in it, which is what we want.
                let _ = std::fs::remove_dir(dir);
            }
            held.file.unlock();
        }
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("exec_id", &self.exec_id)
            .field(
                "locks",
                &self
                    .locks
                    .iter()
                    .map(|held| (&held.want.name, held.want.access))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// One lock to take: a resource and the lock file it maps to.
#[derive(Clone)]
struct Want {
    name: String,
    path: PathBuf,
    access: Access,
    hash: String,
}

/// The lock of the request that could not be taken.
struct Blocked {
    want: Want,
}

/// What one pass over the request found.
enum Attempt {
    /// Every lock is held, and on the file that is at its path.
    Taken(Vec<(Want, lock::LockFile)>),
    /// Somebody else holds one of them.
    Blocked(Blocked),
    /// Every lock could be taken, but a holder record names a root process that is still
    /// running. Back off and look again.
    Predecessor(Want),
    /// A lock file was deleted and re-created (by [`cleanup`]) between the open and the lock,
    /// so the lock is on a file nobody will ever look at. Start over.
    Replaced(Want),
    /// The lock file cannot be opened at all right now: on Windows a file that was just
    /// deleted stays unopenable until the last handle to it closes, and [`cleanup`] holds
    /// that handle for the instant it takes to unlink.
    Unavailable(std::io::Error),
}

/// The resources of a request, one entry per lock file, in lock-file order.
///
/// A resource listed twice (`build:shared` and `build:exclusive` by mistake) is one lock taken
/// with the stronger access.
fn wants(resources: &[Resource]) -> Vec<Want> {
    let mut wants: Vec<Want> = resources
        .iter()
        .map(|resource| Want {
            name: resource.name.clone(),
            path: resource.path.clone(),
            access: resource.access,
            hash: lock_name(&resource.path),
        })
        .collect();
    wants.sort_by(|left, right| left.hash.cmp(&right.hash));
    let mut unique: Vec<Want> = Vec::with_capacity(wants.len());
    for want in wants {
        match unique.last_mut() {
            Some(last) if last.hash == want.hash => {
                if want.access > last.access {
                    last.access = want.access;
                    last.name = want.name;
                }
            }
            _ => unique.push(want),
        }
    }
    unique
}

/// Tries every lock once, in order. On the first conflict the locks already taken are
/// released by dropping them, and the conflicted one is returned.
fn try_all(locks_dir: &Path, wants: &[Want]) -> Result<Attempt, ExecError> {
    let mut taken = Vec::with_capacity(wants.len());
    for want in wants {
        let path = locks_dir.join(format!("{}.lock", want.hash));
        let file = match lock::LockFile::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                // Windows, a file whose deletion is still pending; anything else is real.
                return Ok(Attempt::Unavailable(error));
            }
            Err(error) => return Err(error.into()),
        };
        if !file.try_lock(want.access)? {
            return Ok(Attempt::Blocked(Blocked { want: want.clone() }));
        }
        // The lock is only worth something if it is on the file the path leads to now. A
        // cleanup between the open and the lock leaves us holding a deleted file while the
        // next request creates and locks another one of the same name.
        if !file.still_at(&path) {
            return Ok(Attempt::Replaced(want.clone()));
        }
        taken.push((want.clone(), file));
    }
    // The OS lock is not the whole story: a predecessor killed while its tree kept running
    // loses the lock before its processes stop. Its record still names the root process, so
    // this only waits longer (§5). The locks just taken are released by dropping `taken`.
    if let Some(want) = wants
        .iter()
        .find(|want| holders::predecessor_alive(locks_dir, &want.path, want.access))
    {
        return Ok(Attempt::Predecessor(want.clone()));
    }
    Ok(Attempt::Taken(taken))
}

/// The line reported while waiting: one per report period, naming the holder.
fn describe(locks_dir: &Path, want: &Want) -> String {
    format!(
        "waiting for {} ({}): {}",
        want.name,
        want.path.display(),
        held_by(locks_dir, want)
    )
}

/// Who is holding the lock, as far as the records know.
fn held_by(locks_dir: &Path, want: &Want) -> String {
    let held = holders(locks_dir, &want.path);
    if held.is_empty() {
        return "held by an unknown process".to_owned();
    }
    held.iter()
        .map(|holder| {
            let agent = holder.agent.as_deref().unwrap_or("an unknown agent");
            format!(
                "held by {agent} · {} · since {}",
                holder.command,
                since(holder)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// `02:43 (4m 12s)`: when the holder started and how long ago that was.
fn since(holder: &Holder) -> String {
    let at = holder.started_at.with_timezone(&chrono::Local);
    format!("{} ({})", at.format("%H:%M"), human(holder.held_for()))
}

/// A duration as a person reads it: `12s`, `4m 12s`, `1h 03m`.
fn human(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60),
    }
}

/// `pid`'s creation time, as that platform can tell it (`None` where it cannot).
///
/// `exec-run` records it next to the PID so a reused PID is not mistaken for the holder; the
/// predecessor check and the nesting check compare the same value.
pub fn process_created(pid: u32) -> Option<u64> {
    holders::created(pid)
}

/// Spreads retries out by ±10%, so two waiters that started together do not take turns
/// hammering the lock in step.
fn jitter(duration: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.subsec_nanos())
        .unwrap_or(0);
    let percent = 90 + (nanos % 21);
    duration.mul_f64(f64::from(percent) / 100.0)
}
