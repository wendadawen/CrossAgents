//! L1b: the executor's process tree, predecessor check and nesting
//!
//! Every test name starts with `exec_`, so `cargo test -p crossagents-core exec` runs them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crossagents_core::exec::{
    Access, Completion, ExecError, ExecutionOutcome, ExecutionPhase, Holder, LockFile, Request,
    Resource, RootExit, StopReason, TreeDisposition, acquire, end_tree, finish_observed,
    holders_dir, inherited_holds, lock_name, lock_path, process_created, spawn, stop_observed,
    wait_tree_empty,
};
use tempfile::TempDir;

fn temp() -> TempDir {
    tempfile::tempdir().expect("a temporary directory")
}

fn resource(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).expect("create the resource directory");
    path
}

fn request(command: &str, path: &Path, access: Access, timeout: Duration) -> Request {
    Request {
        resources: vec![Resource::new("build", path, access)],
        command: command.to_owned(),
        agent: Some("Kai".to_owned()),
        run: Some("27bd5f0e".to_owned()),
        timeout,
        notice_every: Duration::from_millis(100),
    }
}

fn millis(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

// --- A live context is valid only inside the supervised command tree ----------------------

#[tokio::test]
async fn exec_nested_claims_are_checked_before_the_locks_are_skipped() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let other = resource(dir.path(), "other");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Shared, millis(5_000)),
        |_| {},
    )
    .await
    .unwrap();
    let value = format!("{};{}", held.exec_id(), lock_name(&build));
    for (path, access, expected) in [
        (&build, "shared", "covered"),
        (&build, "exclusive", "cannot be upgraded"),
        (&other, "shared", "not held by the outer exec"),
    ] {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_tree_helper"));
        cmd.arg("--check-context")
            .arg(&locks)
            .arg(path)
            .arg(access)
            .arg(expected);
        let (mut child, tree) = spawn(&mut held, &mut cmd).unwrap();
        // A genuine context copied to an independent process does not grant access.
        assert!(
            inherited_holds(
                &locks,
                &value,
                &[Resource::new("build", &build, Access::Shared)]
            )
            .unwrap()
            .is_none()
        );
        assert!(child.wait().await.unwrap().success());
        wait_tree_empty(&tree).await.unwrap();
    }
}

#[tokio::test]
async fn exec_nested_claim_needs_a_real_locked_file_and_live_tree() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .unwrap();
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_sleeper"));
    cmd.arg("500");
    let (mut child, tree) = spawn(&mut held, &mut cmd).unwrap();
    let record = holders_dir(&locks, &build).join(format!("{}.json", held.exec_id()));
    let holder = Holder::read(&record).unwrap();
    let value = format!("{};{}", held.exec_id(), lock_name(&build));
    let resources = vec![Resource::new("build", &build, Access::Exclusive)];
    assert!(
        inherited_holds(&locks, &value, &resources)
            .unwrap()
            .is_none()
    );
    child.wait().await.unwrap();
    wait_tree_empty(&tree).await.unwrap();
    drop(held);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    holder.write(&record).unwrap();
    assert!(
        inherited_holds(&locks, &value, &resources)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn exec_nested_context_rejects_a_mismatched_lock_file_identity() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .unwrap();
    let marker = dir.path().join("record-ready");
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_tree_helper"));
    cmd.arg("--check-context")
        .arg(&locks)
        .arg(&build)
        .arg("exclusive")
        .arg("absent")
        .arg(&marker);
    let (mut child, tree) = spawn(&mut held, &mut cmd).unwrap();
    let record = holders_dir(&locks, &build).join(format!("{}.json", held.exec_id()));
    let mut holder = Holder::read(&record).unwrap();
    let other_file = dir.path().join("other.lock");
    let _other = LockFile::open(&other_file).unwrap();
    holder.lock_file = Some(crossagents_core::exec::path_id(&other_file).unwrap());
    holder.write(&record).unwrap();
    std::fs::write(marker, "ready").unwrap();
    assert!(child.wait().await.unwrap().success());
    wait_tree_empty(&tree).await.unwrap();
}

// --- §4.5: a stale CROSSAGENTS_HELD value is not an outer hold -----------------------------

/// A `CROSSAGENTS_HELD` value for `path` whose holder record names a root process that is
/// gone (PID 4 with creation time 1), leaving a stale context in a long-lived shell. The
/// lock file still exists, but the original executor is gone.
fn stale_held(locks: &Path, path: &Path, exec_id: &str, access: Access) -> (LockFile, String) {
    std::fs::create_dir_all(locks).expect("create the locks directory");
    let file = LockFile::open(&lock_path(locks, path)).expect("open the lock file");
    let record = holders_dir(locks, path).join(format!("{exec_id}.json"));
    std::fs::create_dir_all(record.parent().expect("the holders directory"))
        .expect("create the holders directory");
    Holder {
        exec_id: exec_id.to_owned(),
        resource: "build".to_owned(),
        path: path.to_path_buf(),
        access,
        command: "cargo test".to_owned(),
        agent: Some("Kai".to_owned()),
        run: None,
        root_pid: Some(4),
        root_created: Some(1),
        tree: None,
        executor_pid: Some(4),
        executor_created: Some(1),
        lock_file: Some(crossagents_core::exec::path_id(&lock_path(locks, path)).unwrap()),
        started_at: chrono::Utc::now(),
    }
    .write(&record)
    .expect("write the record");
    let value = format!("{exec_id};{}", lock_name(path));
    (file, value)
}

#[tokio::test]
async fn exec_stale_held_value_does_not_report_a_missing_resource() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let declared = resource(dir.path(), "declared");
    let other = resource(dir.path(), "other");
    let (_file, value) = stale_held(
        &locks,
        &declared,
        "11111111111111111111111111111111",
        Access::Shared,
    );

    // An outer exec that is gone never declared `other` — but that is not a request mistake,
    // it means the environment value is worthless, so the locks are taken normally.
    let resources = vec![Resource::new("other", other.clone(), Access::Shared)];
    assert!(
        inherited_holds(&locks, &value, &resources)
            .expect("a stale value is not an error")
            .is_none(),
        "a dead outer exec must not turn a new resource into a Nesting error"
    );
    acquire(
        &locks,
        &request("cargo check", &other, Access::Shared, millis(5_000)),
        |_| {},
    )
    .await
    .expect("the request takes the locks like any other");
}

#[tokio::test]
async fn exec_stale_shared_value_does_not_block_an_exclusive_request() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let (_file, value) = stale_held(
        &locks,
        &build,
        "11111111111111111111111111111111",
        Access::Shared,
    );

    let resources = vec![Resource::new("build", build.clone(), Access::Exclusive)];
    assert!(
        inherited_holds(&locks, &value, &resources)
            .expect("a stale value is not an error")
            .is_none(),
        "a dead outer exec's shared claim cannot be an upgrade error"
    );
    acquire(
        &locks,
        &request("cargo test", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("the request takes the lock normally and runs");
}

// --- §5 conclusion 3: a predecessor's root process holds the lock until it is gone ----------

#[tokio::test]
async fn exec_waits_for_a_live_predecessor_root_process() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");

    let mut child = Command::new(env!("CARGO_BIN_EXE_exec_sleeper"))
        .arg("1500")
        .spawn()
        .expect("start the predecessor");
    let pid = child.id();
    let record = holders_dir(&locks, &build).join("previous.json");
    std::fs::create_dir_all(record.parent().expect("the holders directory"))
        .expect("create the holders directory");
    Holder {
        exec_id: "previous".to_owned(),
        resource: "build".to_owned(),
        path: build.clone(),
        access: Access::Exclusive,
        command: "cargo test".to_owned(),
        agent: Some("Kai".to_owned()),
        run: None,
        root_pid: Some(pid),
        root_created: process_created(pid),
        tree: None,
        executor_pid: None,
        executor_created: None,
        lock_file: None,
        started_at: chrono::Utc::now(),
    }
    .write(&record)
    .expect("write the predecessor's record");

    let started = Instant::now();
    let held = acquire(
        &locks,
        &request(
            "cargo build",
            &build,
            Access::Exclusive,
            Duration::from_secs(8),
        ),
        |_| {},
    )
    .await
    .expect("the lock comes free once the predecessor is gone");
    assert!(
        started.elapsed() >= Duration::from_millis(1_000),
        "the lock was taken while the predecessor's root process was still running \
         (after {:?})",
        started.elapsed()
    );
    assert!(
        !record.exists(),
        "a record whose process is gone is deleted"
    );
    drop(held);
    child.wait().expect("the predecessor exits");
}

// --- §4.3 and §7 item 4: the lock lives until the whole tree ends ---------------------------

#[tokio::test]
async fn exec_holds_the_lock_until_the_tree_ends() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("take the lock");

    // The helper leaves a grandchild behind and exits. If
    // the executor released the lock when the root
    // process exited, the next acquire would get in here.
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_tree_helper"));
    cmd.arg("1200");
    let (mut child, tree) = spawn(&mut held, &mut cmd).expect("start the tree");
    let status = child.wait().await.expect("wait for the root");
    assert_eq!(
        status.code(),
        Some(0),
        "the helper must receive CROSSAGENTS_HELD"
    );

    // Root gone, grandchild still running: the lock must still be held.
    assert!(
        tree.active_processes().expect("ask the tree") >= 1,
        "the grandchild should still be in the tree"
    );
    let error = acquire(
        &locks,
        &request("cargo build", &build, Access::Exclusive, millis(400)),
        |_| {},
    )
    .await
    .expect_err("the tree is still running, the lock cannot be free");
    assert!(matches!(error, ExecError::Timeout { .. }), "{error}");

    wait_tree_empty(&tree).await.expect("the tree ends");
    assert_eq!(
        tree.active_processes().expect("ask the tree"),
        0,
        "the tree is empty now"
    );
    drop(held);

    acquire(
        &locks,
        &request("cargo build", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("after the tree is gone the lock comes free");
}

// --- §4.4: the record names the root process and its tree ----------------------------------

#[tokio::test]
async fn exec_records_the_root_process_and_its_tree() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("sleeper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("take the lock");

    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_sleeper"));
    cmd.arg("200");
    let (mut child, tree) = spawn(&mut held, &mut cmd).expect("start the tree");
    let pid = child.id();
    let seen = crossagents_core::exec::holders(&locks, &build);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].root_pid, pid, "the record names the root process");
    assert_eq!(
        seen[0].root_created,
        process_created(pid.expect("a pid")),
        "and its creation time, so a reused PID is not mistaken for it"
    );
    assert!(seen[0].tree.is_some(), "and the job or process group");

    let status = child.wait().await.expect("wait for the command");
    assert_eq!(status.code(), Some(0));
    wait_tree_empty(&tree).await.expect("the tree ends");
}

// --- What a command leaves running on purpose is ended after a grace (2026-10-29) ----------

/// `VCTIP.EXE` in small: an MSVC link leaves it behind for minutes, and a worker's
/// `cargo test` held its lock — and did not return — until someone killed it by hand.
#[tokio::test]
async fn exec_what_a_command_leaves_running_is_ended_after_the_grace() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("take the lock");

    // The grandchild would sleep for a minute after the root is gone.
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_tree_helper"));
    cmd.arg("60000");
    let (mut child, mut tree) = spawn(&mut held, &mut cmd).expect("start the tree");
    let status = child.wait().await.expect("wait for the root");
    assert_eq!(status.code(), Some(0));

    let started = Instant::now();
    let (outcome, ended) = finish_observed(
        tree.pid(),
        RootExit::from(status),
        Completion::Finished,
        &mut tree,
        millis(300),
    )
    .await;
    let ended = ended.expect("the tree is ended");
    assert!(matches!(
        outcome,
        ExecutionOutcome::Started {
            pid: Some(_),
            root: RootExit::Exited { code: 0 },
            tree: TreeDisposition::Terminated,
            completion: Completion::Finished,
        }
    ));
    assert!(
        ended >= 1,
        "the grandchild was still running and had to be ended"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "it must not wait out the grandchild's minute: {:?}",
        started.elapsed()
    );
    assert_eq!(tree.active_processes().expect("ask the tree"), 0);
    drop(held);

    acquire(
        &locks,
        &request("cargo build", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("the lock comes free once the leftover is ended");
}

/// A tree that empties within the grace is left to end by itself: nothing is killed.
#[tokio::test]
async fn exec_a_tree_that_ends_within_the_grace_is_left_alone() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5_000)),
        |_| {},
    )
    .await
    .expect("take the lock");

    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_tree_helper"));
    cmd.arg("300");
    let (mut child, mut tree) = spawn(&mut held, &mut cmd).expect("start the tree");
    assert_eq!(
        child.wait().await.expect("wait for the root").code(),
        Some(0)
    );
    assert_eq!(
        end_tree(&mut tree, millis(10_000))
            .await
            .expect("the tree ends"),
        0,
        "the grandchild ended by itself"
    );
}

/// A deadline and an explicit cancellation must survive the root's actual termination status.
#[tokio::test]
async fn exec_controlled_stops_keep_the_real_root_and_tree() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5000)),
        |_| {},
    )
    .await
    .unwrap();
    for (reason, expected) in [
        (
            StopReason::TimedOut,
            Completion::TimedOut {
                phase: ExecutionPhase::Running,
            },
        ),
        (
            StopReason::Cancelled,
            Completion::Cancelled {
                phase: ExecutionPhase::Running,
            },
        ),
    ] {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_sleeper"));
        cmd.arg("60000");
        let (mut child, mut tree) = spawn(&mut held, &mut cmd).unwrap();
        if reason == StopReason::TimedOut {
            assert!(
                tokio::time::timeout(millis(25), child.wait())
                    .await
                    .is_err()
            );
        }
        let (outcome, drained) = stop_observed(&mut child, &mut tree, reason).await;
        assert!(drained.is_ok());
        assert!(matches!(outcome, ExecutionOutcome::Started {
            pid: Some(_), root: RootExit::Exited { .. } | RootExit::Signalled { .. },
            tree: TreeDisposition::Empty | TreeDisposition::Terminated, completion,
        } if completion == expected));
        assert!(!outcome.passed());
    }
}

#[tokio::test]
async fn exec_unobservable_tree_does_not_erase_root_exit_or_pass() {
    let dir = temp();
    let locks = dir.path().join("locks");
    let build = resource(dir.path(), "build");
    let mut held = acquire(
        &locks,
        &request("helper", &build, Access::Exclusive, millis(5000)),
        |_| {},
    )
    .await
    .unwrap();
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_exec_sleeper"));
    cmd.arg("10");
    let (mut child, mut tree) = spawn(&mut held, &mut cmd).unwrap();
    let status = child.wait().await.unwrap();
    tree.kill(); // supervision handle is no longer available to confirm convergence
    let (outcome, drained) = finish_observed(
        tree.pid(),
        RootExit::from(status),
        Completion::Finished,
        &mut tree,
        millis(10),
    )
    .await;
    assert!(drained.is_err());
    assert_eq!(outcome.exit_code(), Some(0));
    assert!(!outcome.passed());
    assert!(matches!(
        outcome,
        ExecutionOutcome::Started {
            tree: TreeDisposition::Unknown,
            ..
        }
    ));
}
