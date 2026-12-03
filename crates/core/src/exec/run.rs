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

use super::{Access, ExecError, Held, Holder, LockFile, Request, Resource, acquire, lock_name};
use crate::process::{Tree, in_recorded_tree, spawn_tree_strict};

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
/// the tree (job or process group). The command runs in a strict tree ([`spawn_tree_strict`]):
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
    held.prepare_process()?;
    cmd.env(HELD_ENV, held_value(held));
    let (mut child, tree) = spawn_tree_strict(cmd, held.exec_id())?;
    let Some(pid) = child.id() else {
        let _ = child.start_kill();
        return Err(io::Error::other("the started process has no pid"));
    };
    if let Err(error) = held.set_process(pid, &tree.record()) {
        let _ = child.start_kill();
        return Err(error);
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
    tree.end();
    match tokio::time::timeout(END_WAIT, wait_tree_empty(tree)).await {
        Ok(waited) => waited.map(|()| left),
        Err(_) => Err(io::Error::other(format!(
            "{left} process(es) left in the tree were ended but still had not exited after {}s",
            END_WAIT.as_secs()
        ))),
    }
}

/// Takes the locks, runs `cmd` under them and returns the command's exit status.
///
/// Waiting notices go to stderr; the CLI is the caller that wants them. A request the outer
/// exec already covers runs without taking the locks again (§4.5); everything else goes
/// through [`acquire`], [`spawn`] and [`end_tree`].
pub async fn run(
    locks_dir: &Path,
    req: &Request,
    cmd: &mut tokio::process::Command,
) -> Result<ExitStatus, ExecError> {
    let start = std::time::Instant::now();
    if let Ok(value) = std::env::var(HELD_ENV) {
        loop {
            match check_inherited(locks_dir, &value, &req.resources)? {
                Context::Held(_) => {
                    // The outer executor's tree already covers this process. The child
                    // inherits its context and remains in that tree.
                    let mut child = cmd.spawn()?;
                    return Ok(child.wait().await?);
                }
                Context::Starting if start.elapsed() < req.timeout => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                _ => break,
            }
        }
    }
    let mut remaining = req.clone();
    remaining.timeout = req.timeout.saturating_sub(start.elapsed());
    let mut held = acquire(locks_dir, &remaining, |line| eprintln!("{line}")).await?;
    let (mut child, mut tree) = spawn(&mut held, cmd)?;
    let status = child.wait().await?;
    let ended = end_tree(&mut tree, LEFTOVER_GRACE).await?;
    if ended > 0 {
        eprintln!(
            "crossagents: the command finished, but {ended} process(es) it started were still \
             running {}s later; ended them to let the lock go",
            LEFTOVER_GRACE.as_secs()
        );
    }
    Ok(status)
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
