use std::path::Path;

use chrono::Utc;

use super::git::{Merged, Scratch, current_tree, merge_trees, ops_between, write_ops};
use super::*;

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git_out(dir.path(), &["init", "-q", "-b", "main"]);
    git_out(dir.path(), &["config", "core.autocrlf", "false"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
    std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    git_out(dir.path(), &["add", "-A"]);
    git_out(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

/// A commit holding the working copy of `dir` (as a worker's result would): the snapshot
/// of it, and the worker's tree on top.
fn snapshot_commit(dir: &Path, message: &str) -> String {
    let index = Scratch::file("test-index");
    let path = index.path();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .env("GIT_INDEX_FILE", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    run(&["read-tree", "HEAD"]);
    run(&["add", "-A", "--", "."]);
    let tree = run(&["write-tree"]);
    run(&["commit-tree", &tree, "-p", "HEAD", "-m", message])
}

/// Commits everything in `dir` on top of `parent`, as a worker's integration result.
fn result_commit(dir: &Path, parent: &str, message: &str) -> String {
    let tree = current_tree_blocking(dir);
    git_out(dir, &["commit-tree", &tree, "-p", parent, "-m", message])
}

fn current_tree_blocking(dir: &Path) -> String {
    let index = Scratch::file("test-out");
    let path = index.path();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .env("GIT_INDEX_FILE", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    run(&["read-tree", "HEAD"]);
    run(&["add", "-A", "--", "."]);
    run(&["write-tree"])
}

/// Everything the person's index and HEAD say; an apply must leave both alone. (The
/// working tree itself changes — that is what an apply is for.)
fn personal_state(dir: &Path) -> String {
    format!(
        "{}\n{}\n{}",
        git_out(dir, &["diff", "--cached"]),
        git_out(dir, &["ls-files", "--stage"]),
        git_out(dir, &["rev-parse", "HEAD"]),
    )
}

#[tokio::test]
async fn a_clean_result_is_written_without_touching_the_index_or_committing() {
    let dir = repo();
    // The person's own work: an uncommitted edit and an untracked file.
    std::fs::write(dir.path().join("a.txt"), "person\n").unwrap();
    std::fs::write(dir.path().join("mine.txt"), "mine\n").unwrap();
    let base = snapshot_commit(dir.path(), "snapshot");
    // A worker edits b.txt, adds c.txt and deletes nothing, on top of the snapshot.
    std::fs::write(dir.path().join("b.txt"), "worker\n").unwrap();
    std::fs::write(dir.path().join("c.txt"), "new\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    // Back to the person's working copy.
    git_out(dir.path(), &["checkout", "--", "b.txt"]);
    std::fs::remove_file(dir.path().join("c.txt")).unwrap();

    let state = dir.path().join("state.json");
    let before = personal_state(dir.path());
    let outcome = apply(dir.path(), &base, &result, &state).await.unwrap();
    let Outcome::Applied { files, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(files, ["b.txt", "c.txt"]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "worker\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("c.txt")).unwrap(),
        "new\n"
    );
    // The person's own work stayed as it was.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "person\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mine.txt")).unwrap(),
        "mine\n"
    );
    assert_eq!(personal_state(dir.path()), before, "index or HEAD moved");
}

#[tokio::test]
async fn deletions_moves_and_binaries_are_covered() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::remove_file(dir.path().join("a.txt")).unwrap();
    std::fs::rename(dir.path().join("b.txt"), dir.path().join("moved.txt")).unwrap();
    std::fs::write(dir.path().join("blob.bin"), [0u8, 159, 146, 150, 255]).unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    // The person's working copy is back to the snapshot's.
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
    let _ = std::fs::remove_file(dir.path().join("moved.txt"));
    std::fs::remove_file(dir.path().join("blob.bin")).unwrap();

    let state = dir.path().join("state.json");
    let outcome = apply(dir.path(), &base, &result, &state).await.unwrap();
    assert!(outcome.applied(), "{outcome:?}");
    assert!(!dir.path().join("a.txt").exists());
    assert!(!dir.path().join("b.txt").exists());
    assert_eq!(
        std::fs::read(dir.path().join("blob.bin")).unwrap(),
        [0u8, 159, 146, 150, 255]
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("moved.txt")).unwrap(),
        "two\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_executable_bit_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("run.sh"), "#!/bin/sh\n").unwrap();
    let mut perms = std::fs::metadata(dir.path().join("run.sh"))
        .unwrap()
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(dir.path().join("run.sh"), perms).unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    std::fs::remove_file(dir.path().join("run.sh")).unwrap();

    let outcome = apply(dir.path(), &base, &result, &dir.path().join("state.json"))
        .await
        .unwrap();
    assert!(outcome.applied(), "{outcome:?}");
    let mode = std::fs::metadata(dir.path().join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "mode {mode:o}");
}

#[tokio::test]
async fn line_endings_follow_git_attributes() {
    let dir = repo();
    std::fs::write(dir.path().join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    git_out(dir.path(), &["add", "-A"]);
    git_out(dir.path(), &["commit", "-q", "-m", "attributes"]);
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("b.txt"), "worker\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    // `commit-tree` took the normalized blobs; put the person's file back.
    std::fs::write(dir.path().join("b.txt"), "two\r\n").unwrap();

    let outcome = apply(dir.path(), &base, &result, &dir.path().join("state.json"))
        .await
        .unwrap();
    assert!(outcome.applied(), "{outcome:?}");
    let bytes = std::fs::read(dir.path().join("b.txt")).unwrap();
    assert_eq!(
        bytes, b"worker\r\n",
        "the checkout filter must write CRLF, got {bytes:?}"
    );
}

#[tokio::test]
async fn a_conflict_with_the_person_writes_nothing() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("b.txt"), "worker\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    // The person edited the same file after the snapshot.
    std::fs::write(dir.path().join("b.txt"), "person\n").unwrap();
    let before = personal_state(dir.path());

    let outcome = apply(dir.path(), &base, &result, &dir.path().join("state.json"))
        .await
        .unwrap();
    let Outcome::Conflict { files, detail } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(files, ["b.txt"]);
    assert!(detail.contains("worker"), "{detail}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "person\n"
    );
    assert_eq!(personal_state(dir.path()), before);
}

#[tokio::test]
async fn applying_the_same_result_again_writes_nothing() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("b.txt"), "worker\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
    let state = dir.path().join("state.json");

    let first = apply(dir.path(), &base, &result, &state).await.unwrap();
    assert!(matches!(first, Outcome::Applied { .. }), "{first:?}");
    // A second call — a retried accept, the person's button, a restart — is a no-op.
    std::fs::write(dir.path().join("b.txt"), "worker\nlater\n").unwrap();
    let again = apply(dir.path(), &base, &result, &state).await.unwrap();
    assert!(matches!(again, Outcome::AlreadyApplied { .. }), "{again:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "worker\nlater\n",
        "the person's later edit is not overwritten"
    );
}

#[tokio::test]
async fn an_interrupted_apply_is_finished_without_redoing_or_overwriting() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("a.txt"), "worker-a\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "worker-b\n").unwrap();
    std::fs::write(dir.path().join("c.txt"), "new\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
    std::fs::remove_file(dir.path().join("c.txt")).unwrap();

    // What an interrupted apply leaves: a journal, one file written, one not, and one
    // the person touched after the interruption.
    let prefix = String::new();
    let current = current_tree(dir.path()).await.unwrap();
    let merged = match merge_trees(dir.path(), &base, &current, &result)
        .await
        .unwrap()
    {
        Merged::Tree(tree) => tree,
        Merged::Conflicts(files) => panic!("{files:?}"),
    };
    let ops = ops_between(dir.path(), &prefix, &current, &merged)
        .await
        .unwrap();
    let state_path = dir.path().join("state.json");
    let state = State {
        pending: Some(Pending {
            result: result.clone(),
            base: base.clone(),
            current,
            merged: merged.clone(),
            at: Utc::now(),
            files: ops.iter().map(|op| op.path.clone()).collect(),
            own_changes: Vec::new(),
        }),
        ..Default::default()
    };
    state.write(&state_path).unwrap();
    // Write only a.txt out of the three.
    let only_a = ops
        .iter()
        .filter(|op| op.path == "a.txt")
        .cloned()
        .collect::<Vec<_>>();
    write_ops(dir.path(), &prefix, &merged, &only_a)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "worker-a\n"
    );
    // The person edits an unrelated file while the hub is down.
    std::fs::write(dir.path().join("mine.txt"), "mine\n").unwrap();

    let outcome = apply(dir.path(), &base, &result, &state_path)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Applied { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "worker-b\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("c.txt")).unwrap(),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mine.txt")).unwrap(),
        "mine\n",
        "the person's unrelated edit is kept"
    );
    // Done once.
    let again = apply(dir.path(), &base, &result, &state_path)
        .await
        .unwrap();
    assert!(matches!(again, Outcome::AlreadyApplied { .. }), "{again:?}");
}

#[tokio::test]
async fn a_write_that_fails_halfway_leaves_a_record_and_finishes_on_the_next_call() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("a.txt"), "worker-a\n").unwrap();
    std::fs::write(dir.path().join("c.txt"), "new\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    // Back to the person's content, with a directory where the result adds a file: the
    // write of a.txt comes first and works, c.txt then fails.
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    std::fs::remove_file(dir.path().join("c.txt")).unwrap();
    std::fs::create_dir(dir.path().join("c.txt")).unwrap();
    let state_path = dir.path().join("state.json");
    let before = personal_state(dir.path());

    let failed = apply(dir.path(), &base, &result, &state_path).await;
    assert!(failed.is_err(), "the write had to fail: {failed:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "worker-a\n",
        "the file written before the failure stays written"
    );
    assert!(dir.path().join("c.txt").is_dir());
    let journal = State::read(&state_path).unwrap();
    assert!(
        journal.pending.is_some() && journal.applied.is_none(),
        "a half-written apply is on record: {journal:?}"
    );

    // Whatever caused the failure is gone: the next call finishes it, without redoing
    // what is already there or touching the person's index.
    std::fs::remove_dir(dir.path().join("c.txt")).unwrap();
    let outcome = apply(dir.path(), &base, &result, &state_path)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Applied { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("c.txt")).unwrap(),
        "new\n"
    );
    assert_eq!(personal_state(dir.path()), before);
    assert!(State::read(&state_path).unwrap().applied.is_some());
}

#[tokio::test]
async fn rerun_selects_only_matching_checks_and_reports_failure() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("crossagents.toml"),
        "[run]\nchecks = [{ command = 'exit 1', paths = ['src'] }, { command = 'exit 0', paths = ['other'] }]\n").unwrap();
    let report = rerun(dir.path(), &["src/a.rs".into()], &crate::verify::ShellVerifier::default())
        .await
        .unwrap();
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].command, "exit 1");
    assert!(!report.results[0].passed);
    assert!(report.error.is_none());
}
#[tokio::test]
async fn a_file_both_sides_changed_is_merged_and_marked_as_the_persons_own() {
    let dir = repo();
    std::fs::write(dir.path().join("notes.txt"), "one\ntwo\nthree\n").unwrap();
    git_out(dir.path(), &["add", "-A"]);
    git_out(dir.path(), &["commit", "-q", "-m", "notes"]);
    let base = snapshot_commit(dir.path(), "snapshot");
    // The worker edits the first line; the person edits the last one meanwhile.
    std::fs::write(dir.path().join("notes.txt"), "ONE\ntwo\nthree\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    std::fs::write(dir.path().join("notes.txt"), "one\ntwo\nTHREE\n").unwrap();

    let outcome = apply(dir.path(), &base, &result, &dir.path().join("state.json"))
        .await
        .unwrap();
    let Outcome::Applied {
        own_changes,
        checked_in_dir,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "ONE\ntwo\nTHREE\n"
    );
    assert_eq!(own_changes, ["notes.txt"]);
    assert!(!checked_in_dir, "the checks saw the worker's side only");
}

#[tokio::test]
async fn a_later_result_applies_on_top_of_the_last_one() {
    let dir = repo();
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("b.txt"), "first\n").unwrap();
    let first = result_commit(dir.path(), &base, "first");
    std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
    let state = dir.path().join("state.json");
    apply(dir.path(), &base, &first, &state).await.unwrap();
    // The person edits what the first worker wrote; a second worker adds another file.
    std::fs::write(dir.path().join("b.txt"), "first, edited\n").unwrap();
    std::fs::write(dir.path().join("d.txt"), "second\n").unwrap();
    let second = result_commit(dir.path(), &first, "second");
    std::fs::remove_file(dir.path().join("d.txt")).unwrap();

    // Base for the new delta is the first result, not the snapshot: the person's edit is
    // theirs, not a conflict with work already applied.
    let outcome = apply(dir.path(), &first, &second, &state).await.unwrap();
    assert!(matches!(outcome, Outcome::Applied { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "first, edited\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("d.txt")).unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn a_workspace_below_the_repository_top_is_still_the_person_s() {
    let dir = repo();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/x.txt"), "x\n").unwrap();
    git_out(dir.path(), &["add", "-A"]);
    git_out(dir.path(), &["commit", "-q", "-m", "sub"]);
    let workspace = dir.path().join("sub");
    // A snapshot from the subdirectory holds the whole tree; its commit is the base.
    let base = snapshot_commit(&workspace, "snapshot");
    std::fs::write(workspace.join("x.txt"), "worker\n").unwrap();
    let result = result_commit(&workspace, &base, "worker");
    std::fs::write(workspace.join("x.txt"), "x\n").unwrap();

    let outcome = apply(&workspace, &base, &result, &workspace.join("state.json"))
        .await
        .unwrap();
    assert!(outcome.applied(), "{outcome:?}");
    assert_eq!(
        std::fs::read_to_string(workspace.join("x.txt")).unwrap(),
        "worker\n"
    );
    // Nothing above the workspace was touched.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "one\n"
    );
}

struct RecordingVerifier {
    seen: std::sync::Mutex<Vec<Vec<String>>>,
}

#[async_trait::async_trait]
impl crate::verify::Verifier for RecordingVerifier {
    async fn check(&self, _: &Path, commands: &[String]) -> Vec<crossagents_core::CheckResult> {
        crate::engine::lock_unpoisoned(&self.seen).push(commands.to_vec());
        commands
            .iter()
            .map(|c| crossagents_core::CheckResult {
                command: c.clone(),
                exit_code: Some(0),
                passed: true,
                output: "mocked".into(),
            })
            .collect()
    }
}

#[tokio::test]
async fn apply_with_uses_supplied_verifier_for_own_changes_rerun() {
    let dir = repo();
    std::fs::write(
        dir.path().join("crossagents.toml"),
        "[run]\nchecks = [{ command = 'false', paths = ['notes.txt'] }]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("notes.txt"), "one\ntwo\nthree\n").unwrap();
    git_out(dir.path(), &["add", "-A"]);
    git_out(dir.path(), &["commit", "-q", "-m", "notes"]);
    let base = snapshot_commit(dir.path(), "snapshot");
    std::fs::write(dir.path().join("notes.txt"), "ONE\ntwo\nthree\n").unwrap();
    let result = result_commit(dir.path(), &base, "worker");
    std::fs::write(dir.path().join("notes.txt"), "one\ntwo\nTHREE\n").unwrap();

    let verifier = RecordingVerifier {
        seen: std::sync::Mutex::new(Vec::new()),
    };
    let outcome = apply_with(
        dir.path(),
        &base,
        &result,
        &dir.path().join("state.json"),
        &verifier,
    )
    .await
    .unwrap();
    let Outcome::Applied { rerun, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let report = rerun.expect("rerun expected for own_changes");
    assert!(report.results.iter().all(|r| r.passed));
    assert_eq!(
        *crate::engine::lock_unpoisoned(&verifier.seen),
        vec![vec!["false".to_owned()]]
    );
}
