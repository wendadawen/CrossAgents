//! Holder records: who holds a lock right now.
//!
//! The lock file carries no information, so each `exec` writes its own record next to it,
//! `<hash>.holders/<exec-id>.json`. Several shared holders each write their own file and
//! never overwrite one another. A record can only make a newcomer wait longer — the lock
//! itself decides who runs — so a stale one is a display problem, not a correctness one:
//! records whose process is gone are skipped when read and deleted by [`cleanup`].

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::lock::{FileId, LockFile};
use super::{Access, ExecError};

/// One `exec` holding one lock.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Holder {
    pub exec_id: String,
    /// The resource's name (`build`), as the caller named it.
    pub resource: String,
    /// The resolved resource identity, so records remain valid regardless of child cwd.
    pub path: PathBuf,
    pub access: Access,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The run the caller is part of, if it said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The root process of the command tree; empty until `exec-run` has started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_pid: Option<u32>,
    /// The root process's creation time, so a reused PID is not mistaken for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_created: Option<u64>,
    /// Job name or process group number of the tree (`exec-run` fills it in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The process that owns the OS lock (distinct from the command's root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_created: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_file: Option<FileId>,
    pub started_at: DateTime<Utc>,
}

impl Holder {
    /// Whether the process this record names is still the one that wrote it.
    ///
    /// A record without a PID was written between taking the lock and starting the command;
    /// it counts as live.
    pub fn alive(&self) -> bool {
        match self.root_pid {
            Some(pid) => alive_since(pid, self.root_created),
            None => true,
        }
    }

    /// The owning executor is still the process that took the locks.
    pub(super) fn executor_alive(&self) -> bool {
        match (self.executor_pid, self.executor_created) {
            (Some(pid), Some(created)) => alive_since(pid, Some(created)),
            _ => false,
        }
    }

    /// How long ago the holder took the lock.
    pub fn held_for(&self) -> Duration {
        Utc::now()
            .signed_duration_since(self.started_at)
            .to_std()
            .unwrap_or(Duration::ZERO)
    }

    /// Writes the record: a temporary file and a rename, so a reader never sees half of it.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, json)?;
        std::fs::rename(&temporary, path)
    }

    /// Reads one record.
    pub fn read(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        serde_json::from_slice(&bytes).map_err(io::Error::other)
    }
}

/// The records of everybody holding the lock for `path`, oldest first.
///
/// Records whose process is gone are left out: they only ever make a waiter wait longer.
pub fn holders(locks_dir: &Path, path: &Path) -> Vec<Holder> {
    let mut found = read_records(&super::holders_dir(locks_dir, path));
    found.retain(Holder::alive);
    found.sort_by_key(|holder| holder.started_at);
    found
}

/// Whether a record in the lock's directory names a root process that is still the one it
/// was written for, in a way that conflicts with a request for `access`.
///
/// This is the predecessor check of, conclusion 3: on Windows the
/// lock of a killed executor disappears 7–10 ms before the job's processes do, so after
/// taking the lock a newcomer looks at the records and, if the previous root process is still
/// running, releases the lock and tries again. The check only ever makes the newcomer more
/// conservative — it never lets anybody through.
///
/// A record with no PID was written between taking the lock and starting the command; there
/// is nothing to check yet, and the OS lock already decides. A record whose PID is alive but
/// whose creation time differs names a process that is gone: it is deleted, as §4.4 says.
///
/// Shared requests only wait for an exclusive predecessor: two shared holders are supposed to
/// run side by side, and their records must not turn into an exclusive lock.
pub fn predecessor_alive(locks_dir: &Path, path: &Path, access: Access) -> bool {
    let dir = super::holders_dir(locks_dir, path);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return false;
    };
    let mut conflict = false;
    for entry in entries.flatten() {
        let record = entry.path();
        if !entry.file_name().to_string_lossy().ends_with(".json") {
            continue;
        }
        let Ok(holder) = Holder::read(&record) else {
            continue;
        };
        let Some(pid) = holder.root_pid else {
            continue;
        };
        if alive_since(pid, holder.root_created) {
            if access == Access::Exclusive || holder.access == Access::Exclusive {
                conflict = true;
                end_orphaned_tree(&holder, pid);
            }
        } else if !holder.executor_alive() {
            // PID gone, or reused by another process: the record is about a process that is
            // no longer running, and it must not make anybody wait.
            let _ = std::fs::remove_file(&record);
        }
    }
    conflict
}

/// Ends the process group a killed executor left behind (Unix only).
///
/// [`predecessor_alive`] is only asked after the caller has taken the OS lock, and a
/// conflicting record whose root process still runs then means its executor is gone without
/// ending its tree: a running executor still holds the lock, and one that ends normally waits
/// for the tree and deletes its record before it lets go. On Windows the job's
/// `KILL_ON_JOB_CLOSE` ends that tree within milliseconds (§5, conclusion 1). Unix has no
/// such thing — the group would run on, unsupervised, and the newcomer would wait for it
/// until its timeout. So the newcomer does what the job does: `SIGKILL` to the group, then
/// the usual retry finds the root gone.
///
/// Only a record that proves it is still about the same tree is acted on: the creation time
/// must be recorded and match (a reused PID is never signalled — where the platform cannot
/// tell creation times, nothing is killed and the newcomer just waits), the recorded tree
/// must be the group led by the root (`spawn_tree_strict` makes them equal), and the root
/// must still lead that group.
#[cfg(unix)]
fn end_orphaned_tree(holder: &Holder, pid: u32) {
    let Some(created) = holder.root_created else {
        return;
    };
    let Some(group) = holder
        .tree
        .as_deref()
        .and_then(|tree| tree.parse::<u32>().ok())
    else {
        return;
    };
    if group != pid || proc::group_of(pid) != Some(group) || proc::created(pid) != Some(created) {
        return;
    }
    crate::process::kill_group(group);
}

#[cfg(not(unix))]
fn end_orphaned_tree(_holder: &Holder, _pid: u32) {}

/// What [`cleanup`] removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    pub locks: usize,
    pub records: usize,
}

/// Deletes lock files nobody has touched for `older_than` and can be locked exclusively right
/// now, plus holder records whose process is gone.
///
/// A lock file that is in use is never deleted: it is only removed after taking the exclusive
/// lock on it, and the file is unlinked before the lock is dropped.
pub fn cleanup(locks_dir: &Path, older_than: Duration) -> Result<Cleanup, ExecError> {
    let mut done = Cleanup::default();
    let now = SystemTime::now();
    let entries = match std::fs::read_dir(locks_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(done),
        Err(err) => return Err(err.into()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(hash) = name.strip_suffix(".lock") {
            if !older_than_for(entry.metadata().ok(), older_than, now) {
                continue;
            }
            let Ok(lock) = LockFile::open(&path) else {
                continue;
            };
            if !matches!(lock.try_lock(Access::Exclusive), Ok(true)) {
                continue;
            }
            let records = locks_dir.join(format!("{hash}.holders"));
            // A record whose command still runs is how a newcomer finds (and ends) the tree
            // of an executor that died: deleting it would let that tree run on unseen.
            if names_running_process(&records) {
                lock.unlock();
                continue;
            }
            // Both while the exclusive lock is held: nobody can have taken the lock and
            // written a record in between, so the records this removes are all orphans.
            let _ = std::fs::remove_dir_all(&records);
            // Unlink while the lock is held: whoever takes the lock next gets a new file.
            if std::fs::remove_file(&path).is_ok() {
                done.locks += 1;
            }
            lock.unlock();
            drop(lock);
        } else if name.ends_with(".holders") {
            done.records += clean_records(&path, older_than, now);
        }
    }
    Ok(done)
}

/// Whether a record in `dir` names a command process that is still running. A record
/// without a PID has no command yet and names nothing.
fn names_running_process(dir: &Path) -> bool {
    read_records(dir)
        .iter()
        .any(|holder| holder.root_pid.is_some() && holder.alive())
}

/// Removes the records in `dir` that belong to processes which are gone.
fn clean_records(dir: &Path, older_than: Duration, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if !name.to_string_lossy().ends_with(".json") {
            continue;
        }
        let Ok(holder) = Holder::read(&path) else {
            // Unreadable and old: nothing can use it.
            if older_than_for(entry.metadata().ok(), older_than, now) {
                removed += usize::from(std::fs::remove_file(&path).is_ok());
            }
            continue;
        };
        let stale = match holder.root_pid {
            // A record without a PID is one just written; only age makes it stale.
            None => older_than_for(entry.metadata().ok(), older_than, now),
            Some(_) => !holder.alive(),
        };
        if stale && !holder.executor_alive() {
            removed += usize::from(std::fs::remove_file(&path).is_ok());
        }
    }
    removed
}

/// Whether the file's last change is at least `older_than` ago.
fn older_than_for(
    metadata: Option<std::fs::Metadata>,
    older_than: Duration,
    now: SystemTime,
) -> bool {
    metadata
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age >= older_than)
}

/// Every record in `dir`, in whatever order the directory lists them; unreadable files are
/// skipped.
fn read_records(dir: &Path) -> Vec<Holder> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|entry| Holder::read(&entry.path()).ok())
        .collect()
}

/// Process liveness: "that PID is still the process that wrote the record".
#[cfg(windows)]
#[allow(unsafe_code)]
mod proc {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };

    /// Whether `pid` is running: a zero-timeout wait for it to exit.
    pub(super) fn alive(pid: u32) -> bool {
        // SAFETY: the process handle is checked and closed; a zero timeout never blocks.
        unsafe {
            let process = OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if process.is_null() {
                return false;
            }
            let state = WaitForSingleObject(process, 0);
            CloseHandle(process);
            state == WAIT_TIMEOUT
        }
    }

    /// The process's creation time (a `FILETIME`, 100 ns units).
    pub(super) fn created(pid: u32) -> Option<u64> {
        // SAFETY: the process handle is checked and closed; the FILETIMEs are plain out-params.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut creation: FILETIME = std::mem::zeroed();
            let mut exit: FILETIME = std::mem::zeroed();
            let mut kernel: FILETIME = std::mem::zeroed();
            let mut user: FILETIME = std::mem::zeroed();
            let ok = GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user);
            CloseHandle(process);
            if ok == 0 {
                return None;
            }
            Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod proc {
    /// Parses `(state, starttime)` from Linux `/proc/<pid>/stat`.
    /// Field 2 (the command) may contain spaces and parentheses, so count from the last
    /// `)`: the next field is 3 (state), and `starttime` is field 22.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn parse_linux_stat(stat: &str) -> Option<(&str, u64)> {
        let rest = &stat[stat.rfind(')')? + 1..];
        let mut fields = rest.split_whitespace();
        let state = fields.next()?;
        let starttime = fields.nth(18)?.parse().ok()?;
        Some((state, starttime))
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) fn is_dead_linux_state(state: &str) -> bool {
        matches!(state, "Z" | "X" | "x")
    }

    /// Whether `pid` exists and is not a zombie. A process we may not signal still exists (`EPERM`).
    pub(super) fn alive(pid: u32) -> bool {
        let Some(pid_t) = libc::pid_t::try_from(pid).ok().filter(|&p| p > 0) else {
            return false;
        };
        // SAFETY: signal 0 sends nothing; it only asks whether the strictly positive pid exists.
        let exists = unsafe { libc::kill(pid_t, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some((state, _)) = parse_linux_stat(&stat)
            && is_dead_linux_state(state)
        {
            return false;
        }
        true
    }

    /// `starttime` from `/proc/<pid>/stat`, in clock ticks since boot: the closest thing to a
    /// Windows creation time. Returns `None` for gone or zombie processes (matching Apple).
    #[cfg(target_os = "linux")]
    pub(super) fn created(pid: u32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (state, starttime) = parse_linux_stat(&stat)?;
        if is_dead_linux_state(state) {
            return None;
        }
        Some(starttime)
    }

    /// The process's start time from `proc_pidinfo(PROC_PIDTBSDINFO)`, in microseconds since
    /// the epoch. `None` for a process that is gone (a zombie included).
    #[cfg(target_vendor = "apple")]
    pub(super) fn created(pid: u32) -> Option<u64> {
        let pid = libc::c_int::try_from(pid).ok().filter(|&p| p > 0)?;
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a zeroed struct of exactly `size` bytes that the call fills in;
        // an unknown pid only fails the call.
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let written =
                libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
            if written != size {
                return None;
            }
            Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
        }
    }

    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    pub(super) fn created(_pid: u32) -> Option<u64> {
        None
    }

    /// The process group `pid` is in, if it still exists.
    pub(super) fn group_of(pid: u32) -> Option<u32> {
        let pid = libc::pid_t::try_from(pid).ok().filter(|&p| p > 0)?;
        // SAFETY: `getpgid` only reads; an unknown pid fails with `ESRCH`.
        let group = unsafe { libc::getpgid(pid) };
        u32::try_from(group).ok()
    }
}

#[cfg(not(any(windows, unix)))]
mod proc {
    pub(super) fn alive(_pid: u32) -> bool {
        true
    }

    pub(super) fn created(_pid: u32) -> Option<u64> {
        None
    }
}

/// `pid` is still the process recorded (creation time included) and still running.
pub(super) fn alive_since(pid: u32, created: Option<u64>) -> bool {
    match created {
        Some(created) => proc::created(pid) == Some(created) && proc::alive(pid),
        None => proc::alive(pid),
    }
}

/// The creation time to record for `pid`, if the platform can tell.
pub(super) fn created(pid: u32) -> Option<u64> {
    proc::created(pid)
}

#[cfg(all(test, unix))]
mod tests {
    use super::proc::{is_dead_linux_state, parse_linux_stat};

    #[test]
    fn linux_stat_parses_state_and_starttime_with_parens_in_comm() {
        let stat =
            "12345 (my (weird) proc) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987654 20";
        assert_eq!(parse_linux_stat(stat), Some(("S", 987654)));
        assert!(!is_dead_linux_state("S"));
    }

    #[test]
    fn linux_stat_marks_zombie_and_dead_states_exited() {
        let zombie = "12345 (exec_sleeper) Z 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 555 20";
        let (state, start) = parse_linux_stat(zombie).expect("parse zombie stat");
        assert_eq!((state, start), ("Z", 555));
        assert!(is_dead_linux_state(state));
        assert!(is_dead_linux_state("X"));
        assert!(is_dead_linux_state("x"));
    }

    #[test]
    fn non_positive_or_overflowing_pids_are_rejected() {
        use super::proc::{alive, created, group_of};

        for bad in [0, u32::MAX] {
            assert!(!alive(bad), "alive({bad}) must be false");
            assert_eq!(group_of(bad), None, "group_of({bad}) must be None");
            assert_eq!(created(bad), None, "created({bad}) must be None");
        }
    }
}
