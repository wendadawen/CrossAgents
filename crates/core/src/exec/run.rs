//! Running a command under the locks: start the tree, record its root process, wait for the
//! whole tree to end, and pass the locks on to nested `exec`s
//!
//! The order is the one in §4:
//!
//! ```text
//! take every lock → write the holder records → start the tree → wait for the root and then
//! for the whole tree → delete the records → release the locks
//! ```
//!
//! [`acquire`](super::acquire) writes the records with no process in them; [`spawn`] fills in
//! the root process once it exists, because the PID cannot be known before `spawn`. Between
//! the two, the record names no process and only makes waiters more careful.
//!
//! # Nesting
//!
//! Child processes get a context naming the outer executor and its lock files. Every claim
//! is verified against the same live executor, the locked file identity, and membership in
//! its supervised tree (process group on Unix, job on Windows). The context works across
//! programs that close inherited descriptors, such as Node's child process API.
//!
use std::io;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use super::{
    Access, Completion, ExecError, ExecutionOutcome, ExecutionPhase, ExecutionReceipt, Held,
    Holder, LockFile, Request, Resource, RootExit, TreeDisposition, UnknownReason, acquire,
    lock_name,
};
use crate::process::{
    SpawnEvidence, SpawnFailure, SpawnStage, Tree, in_recorded_tree, spawn_tree_strict,
};

/// The environment variable that carries the outer `exec`'s holds into its children
pub const HELD_ENV: &str = "CROSSAGENTS_HELD";

/// How often [`wait_tree_empty`] looks again.
const TREE_POLL: Duration = Duration::from_millis(25);

/// How long [`end_tree`] lets what a command left behind run on after the command exited,
/// before ending it. A build's own processes are done by then (cargo waits for its rustc and
/// linkers); what is left is the kind of helper that outlives its parent on purpose — an
/// MSVC link starts the telemetry process `VCTIP.EXE`, which stayed for many minutes and
/// held a worker's `cargo test` lock with it (2026-10-29).
pub const LEFTOVER_GRACE: Duration = Duration::from_secs(10);

/// How long [`end_tree`] waits for the tree to empty once it has ended it.
const END_WAIT: Duration = Duration::from_secs(5);

/// A context naming the lock records of an outer executor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inherited {
    exec_id: String,
    names: Vec<String>,
}

impl Inherited {
    /// Parses `<exec-id>;<hash>,…`. Path components and malformed IDs are rejected.
    pub fn parse(value: &str) -> Option<Self> {
        let (exec_id, rest) = value.split_once(';')?;
        if !is_hash(exec_id) {
            return None;
        }
        let names: Vec<_> = rest.split(',').map(str::to_owned).collect();
        if !names.iter().all(|name| is_hash(name)) {
            return None;
        }
        Some(Self {
            exec_id: exec_id.to_owned(),
            names,
        })
    }
}

fn is_hash(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Whether an inherited context covers this request. Invalid, stale or unrelated values
/// give `None`. Genuine nested requests that need a new resource or stronger access fail.
pub fn inherited_holds(
    locks_dir: &Path,
    value: &str,
    resources: &[Resource],
) -> Result<Option<Inherited>, ExecError> {
    match check_inherited(locks_dir, value, resources)? {
        Context::Held(inherited) => Ok(Some(inherited)),
        Context::Absent | Context::Starting => Ok(None),
    }
}

enum Context {
    Absent,
    /// The outer executor has locked the files but is still publishing the command tree.
    Starting,
    Held(Inherited),
}

fn check_inherited(
    locks_dir: &Path,
    value: &str,
    resources: &[Resource],
) -> Result<Context, ExecError> {
    let Some(inherited) = Inherited::parse(value) else {
        return Ok(Context::Absent);
    };
    let mut records = Vec::with_capacity(inherited.names.len());
    let mut starting = false;
    for hash in &inherited.names {
        let record = locks_dir
            .join(format!("{hash}.holders"))
            .join(format!("{}.json", inherited.exec_id));
        let Ok(holder) = Holder::read(&record) else {
            return Ok(Context::Absent);
        };
        if holder.exec_id != inherited.exec_id
            || lock_name(&holder.path) != *hash
            || !holder.executor_alive()
        {
            return Ok(Context::Absent);
        }
        let path = locks_dir.join(format!("{hash}.lock"));
        let Ok(file) = LockFile::open(&path) else {
            return Ok(Context::Absent);
        };
        // The record must refer to the current OS-locked file at its claimed access.
        // Checking identity again handles file replacement.
        let probe = match holder.access {
            Access::Shared => Access::Exclusive,
            Access::Exclusive => Access::Shared,
        };
        if file.id().ok() != holder.lock_file
            || holder.lock_file.is_none()
            || !matches!(file.try_lock(probe), Ok(false))
            || !file.still_at(&path)
        {
            return Ok(Context::Absent);
        }
        match (holder.root_pid, holder.tree.as_deref()) {
            (Some(root), Some(tree)) if in_recorded_tree(tree, root) => {
                // A reused root PID must not make a stale record match a new process tree.
                if let Some(created) = super::holders::created(root)
                    && holder.root_created != Some(created)
                {
                    return Ok(Context::Absent);
                }
            }
            (None, None) => starting = true,
            _ => return Ok(Context::Absent),
        }
        records.push(holder);
    }
    if starting {
        return Ok(Context::Starting);
    }
    for resource in resources {
        let hash = lock_name(&resource.path);
        let Some(holder) = records
            .iter()
            .find(|holder| lock_name(&holder.path) == hash)
        else {
            return Err(ExecError::Nesting(format!(
                "resource {} ({}) is not held by the outer exec; declare it in the outer exec: --resource {}",
                resource.name,
                resource.path.display(),
                resource.name
            )));
        };
        if holder.access < resource.access {
            return Err(ExecError::Nesting(format!(
                "resource {} ({}) is held {} by the outer exec and cannot be upgraded to {}; declare it {} in the outer exec",
                resource.name,
                resource.path.display(),
                holder.access.as_str(),
                resource.access.as_str(),
                resource.access.as_str()
            )));
        }
    }
    Ok(Context::Held(inherited))
}

/// Starts `cmd` as the tree that holds `held`'s locks.
///
/// Before the spawn: `CROSSAGENTS_HELD` goes into the child environment.
/// After it: the holder records get the root PID, its creation time and
/// the tree (job or process group). The command runs in a strict tree:
/// when the platform will not give it one the process is killed and nothing is run, because
/// the locks could not then be held until the tree ends (§4.3).
///
/// The caller keeps the [`tokio::process::Child`] and decides what to do with its stdio; it
/// must wait for the child itself and then call [`end_tree`] (or [`wait_tree_empty`]) before
/// releasing `held`.
pub fn spawn(
    held: &mut Held,
    cmd: &mut tokio::process::Command,
) -> io::Result<(tokio::process::Child, Tree)> {
    spawn_observed(held, cmd).map_err(|failure| failure.error)
}

/// Starts the same supervised command, preserving launch evidence on failure.
pub fn spawn_observed(
    held: &mut Held,
    cmd: &mut tokio::process::Command,
) -> Result<(tokio::process::Child, Tree), SpawnFailure> {
    held.prepare_process().map_err(|error| {
        SpawnFailure::new(SpawnStage::Prepare, SpawnEvidence::NotStarted, error)
    })?;
    cmd.env(HELD_ENV, held_value(held));
    let (mut child, tree) = spawn_tree_strict(cmd, held.exec_id())?;
    let pid = tree.pid();
    let Some(pid) = pid else {
        let _ = child.start_kill();
        return Err(SpawnFailure::new(
            SpawnStage::Supervision,
            SpawnEvidence::Started { pid: None },
            io::Error::other("the started process has no pid"),
        ));
    };
    if let Err(error) = held.set_process(pid, &tree.record()) {
        let _ = child.start_kill();
        return Err(SpawnFailure::new(
            SpawnStage::Publish,
            SpawnEvidence::Started { pid: Some(pid) },
            error,
        ));
    }
    Ok((child, tree))
}

/// The `CROSSAGENTS_HELD` value for what `held` has taken.
fn held_value(held: &Held) -> String {
    let mut value = held.exec_id().to_owned();
    value.push(';');
    value.push_str(
        &held
            .locks()
            .iter()
            .map(|lock| lock.name.trim_end_matches(".lock").to_owned())
            .collect::<Vec<_>>()
            .join(","),
    );
    value
}

/// Waits until no process of the tree is left.
///
/// The caller waits for the root process first; this covers what it started and left behind.
/// On Windows it is the job's active process count, on Unix the process group. A daemon that
/// left the group, or a child that broke out of the job, is outside the tree on Unix, as §5
/// records.
pub async fn wait_tree_empty(tree: &Tree) -> io::Result<()> {
    if !tree.is_supervised() {
        return Err(io::Error::other(
            "the command's process tree cannot be observed",
        ));
    }
    loop {
        if tree.is_empty()? {
            return Ok(());
        }
        tokio::time::sleep(TREE_POLL).await;
    }
}

/// After the root process exited: waits up to `grace` for the rest of the tree to end, then
/// ends whatever is still in it and waits for that too. Returns how many processes had to be
/// ended (`0` when the tree emptied by itself).
///
/// The locks are still held throughout, so §4.3 ("released once the tree has ended") holds;
/// only "ended" no longer waits without a limit for a process that never means to stop.
/// An error means the tree could not be watched, or did not empty even after it was ended.
pub async fn end_tree(tree: &mut Tree, grace: Duration) -> io::Result<u32> {
    if let Ok(waited) = tokio::time::timeout(grace, wait_tree_empty(tree)).await {
        waited?;
        return Ok(0);
    }
    let left = tree.active_processes()?;
    if let Err(error) = tree.try_end() {
        tree.kill();
        return Err(error);
    }
    match tokio::time::timeout(END_WAIT, wait_tree_empty(tree)).await {
        Ok(waited) => waited.map(|()| left),
        Err(_) => Err(io::Error::other(format!(
            "{left} process(es) left in the tree were ended but still had not exited after {}s",
            END_WAIT.as_secs()
        ))),
    }
}

/// Completes the tree phase while retaining the independently observed root status and
/// completion cause. A timeout/cancellation is supplied only by a caller that observed its
/// own deadline or cancellation request. The caller must reap the root (including after a
/// controlled stop), and keep any locks until the tree has been collected.
pub async fn finish_observed(
    pid: Option<u32>,
    root: RootExit,
    completion: Completion,
    tree: &mut Tree,
    grace: Duration,
) -> (ExecutionOutcome, io::Result<u32>) {
    let grace = if matches!(completion, Completion::Finished) {
        grace
    } else {
        Duration::ZERO
    };
    let result = end_tree(tree, grace).await;
    (completed_outcome(pid, root, completion, &result), result)
}

/// The observed cause for requesting an immediate process-tree stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Cancelled,
    TimedOut,
}

/// Ends a running command after the caller observed a cancellation or deadline. Reaps the
/// root while waiting for the tree, since an unreaped root can keep a Unix group present.
/// Callers must continue to hold their locks throughout this operation.
pub async fn stop_observed(
    child: &mut tokio::process::Child,
    tree: &mut Tree,
    reason: StopReason,
) -> (ExecutionOutcome, io::Result<u32>) {
    let pid = tree.pid().or_else(|| child.id());
    if !tree.is_supervised() {
        let _ = child.start_kill();
    }
    let (root, result) = tokio::join!(
        tokio::time::timeout(END_WAIT, child.wait()),
        end_tree(tree, Duration::ZERO),
    );
    let root = match root {
        Ok(Ok(status)) => RootExit::from(status),
        _ => RootExit::Unknown,
    };
    let completion = match reason {
        StopReason::Cancelled => Completion::Cancelled {
            phase: ExecutionPhase::Running,
        },
        StopReason::TimedOut => Completion::TimedOut {
            phase: ExecutionPhase::Running,
        },
    };
    (completed_outcome(pid, root, completion, &result), result)
}

fn completed_outcome(
    pid: Option<u32>,
    root: RootExit,
    mut completion: Completion,
    result: &io::Result<u32>,
) -> ExecutionOutcome {
    let tree = match result {
        Ok(0) => TreeDisposition::Empty,
        Ok(_) => TreeDisposition::Terminated,
        Err(_) => {
            if completion == Completion::Finished {
                completion = Completion::Unknown {
                    phase: ExecutionPhase::Drain,
                    reason: UnknownReason::TreeFailure,
                };
            }
            TreeDisposition::Unknown
        }
    };
    if completion == Completion::Finished && root == RootExit::Unknown {
        completion = Completion::Unknown {
            phase: ExecutionPhase::Running,
            reason: UnknownReason::ExitStatusUnknown,
        };
    }
    ExecutionOutcome::Started {
        pid,
        root,
        tree,
        completion,
    }
}

/// Takes the locks, runs `cmd` under them and returns the command's exit status.
/// This is the shell-facing projection of [`run_observed`].
pub async fn run(
    locks_dir: &Path,
    req: &Request,
    cmd: &mut tokio::process::Command,
) -> Result<ExitStatus, ExecError> {
    run_observed(locks_dir, req, cmd).await.1
}

/// The native executor's receipt and its existing shell-facing result. Waiting notices and
/// diagnostics still use stderr. A nested invocation covered by the outer exec runs under
/// that tree; every other one uses the same acquisition and strict supervision as `run`.
pub async fn run_observed(
    locks_dir: &Path,
    req: &Request,
    cmd: &mut tokio::process::Command,
) -> (ExecutionReceipt, Result<ExitStatus, ExecError>) {
    let (outcome, result) = run_command(locks_dir, req, cmd).await;
    (ExecutionReceipt::new(outcome), result)
}

async fn run_command(
    locks_dir: &Path,
    req: &Request,
    cmd: &mut tokio::process::Command,
) -> (ExecutionOutcome, Result<ExitStatus, ExecError>) {
    let start = std::time::Instant::now();
    if let Ok(value) = std::env::var(HELD_ENV) {
        loop {
            match check_inherited(locks_dir, &value, &req.resources) {
                Err(error) => return (ExecutionOutcome::from_acquire_error(&error), Err(error)),
                Ok(Context::Held(_)) => {
                    // The outer executor supervises and drains this tree. This invocation
                    // has evidence only of the child it spawned and waited for.
                    let mut child = match cmd.spawn() {
                        Ok(child) => child,
                        Err(error) => {
                            return spawn_failed(SpawnFailure::new(
                                SpawnStage::Spawn,
                                SpawnEvidence::NotStarted,
                                error,
                            ));
                        }
                    };
                    let pid = child.id();
                    let status = child.wait().await;
                    let (root, completion) = observed_status(&status);
                    return (
                        ExecutionOutcome::Started {
                            pid,
                            root,
                            tree: TreeDisposition::Inherited,
                            completion,
                        },
                        status.map_err(Into::into),
                    );
                }
                Ok(Context::Starting) if start.elapsed() < req.timeout => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                _ => break,
            }
        }
    }
    let mut remaining = req.clone();
    remaining.timeout = req.timeout.saturating_sub(start.elapsed());
    let mut held = match acquire(locks_dir, &remaining, |line| eprintln!("{line}")).await {
        Ok(held) => held,
        Err(error) => return (ExecutionOutcome::from_acquire_error(&error), Err(error)),
    };
    let (mut child, mut tree) = match spawn_observed(&mut held, cmd) {
        Ok(spawned) => spawned,
        Err(failure) => return spawn_failed(failure),
    };
    let pid = tree.pid();
    let status = child.wait().await;
    let (root, completion) = observed_status(&status);
    let (outcome, ended) = finish_observed(pid, root, completion, &mut tree, LEFTOVER_GRACE).await;
    // Retain the old precedence and shell-facing error if the wait or drain failed.
    let result = status.and_then(|status| {
        let ended = ended?;
        if ended > 0 {
            eprintln!(
                "crossagents: the command finished, but {ended} process(es) it started were still \
                 running {}s later; ended them to let the lock go",
                LEFTOVER_GRACE.as_secs()
            );
        }
        Ok(status)
    });
    (outcome, result.map_err(Into::into))
}

fn spawn_failed(failure: SpawnFailure) -> (ExecutionOutcome, Result<ExitStatus, ExecError>) {
    (
        ExecutionOutcome::from_spawn_failure(&failure),
        Err(failure.error.into()),
    )
}

fn observed_status(status: &io::Result<ExitStatus>) -> (RootExit, Completion) {
    match status {
        Ok(status) => {
            let root = RootExit::from(*status);
            let completion = if root == RootExit::Unknown {
                Completion::Unknown {
                    phase: ExecutionPhase::Running,
                    reason: UnknownReason::ExitStatusUnknown,
                }
            } else {
                Completion::Finished
            };
            (root, completion)
        }
        Err(_) => (
            RootExit::Unknown,
            Completion::Unknown {
                phase: ExecutionPhase::Running,
                reason: UnknownReason::WaitFailure,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_parse_rejects_invalid_ids_and_paths() {
        let id = "12345678901234567890123456789012";
        assert!(Inherited::parse(&format!("{id};{id}")).is_some());
        for value in [
            "exec-1;a.lock:shared:3".to_owned(),
            format!("{id};../{id}"),
            format!("{id};"),
            format!("../{id};{id}"),
        ] {
            assert!(Inherited::parse(&value).is_none());
        }
    }
}
