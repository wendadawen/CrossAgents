use std::path::Path;

use crossagents_core::{CoreError, LandMode};

use super::git::{FALLBACK_AUTHOR, git};
use super::*;

mod path_tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::super::targets::path_with_in;

    #[test]
    fn the_shim_dir_leads_then_the_inherited_path_then_the_existing_tool_dirs_once_each() {
        let temp = tempfile::tempdir().unwrap();
        let cargo_bin = temp.path().join("cargo-bin");
        let homebrew = temp.path().join("homebrew");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        std::fs::create_dir_all(&homebrew).unwrap();
        let missing = temp.path().join("not-installed");
        let current = std::env::join_paths([homebrew.as_path(), Path::new("/usr/bin")]).unwrap();
        let tool_dirs = [homebrew.clone(), missing, cargo_bin.clone()];

        let joined = path_with_in(
            Some(Path::new("/home/shims/0.3.60")),
            Some(current.as_os_str()),
            &tool_dirs,
        );
        let expected = std::env::join_paths([
            Path::new("/home/shims/0.3.60"),
            homebrew.as_path(),
            Path::new("/usr/bin"),
            cargo_bin.as_path(),
        ])
        .unwrap();
        assert_eq!(joined, expected.to_string_lossy());
    }

    #[test]
    fn a_missing_path_still_gets_the_shim_dir_and_the_existing_tool_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let nvm = temp.path().join("nvm-bin");
        std::fs::create_dir_all(&nvm).unwrap();
        let joined = path_with_in(Some(Path::new("/home/shims/0.3.60")), None, std::slice::from_ref(&nvm));
        let expected =
            std::env::join_paths([Path::new("/home/shims/0.3.60"), nvm.as_path()]).unwrap();
        assert_eq!(joined, expected.to_string_lossy());
    }

    #[test]
    fn without_a_shim_dir_the_path_is_the_inherited_one_and_the_tool_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let tool = temp.path().join("tool-bin");
        std::fs::create_dir_all(&tool).unwrap();
        let joined = path_with_in(None, Some(OsStr::new("/usr/bin:/bin")), std::slice::from_ref(&tool));
        let expected =
            std::env::join_paths([Path::new("/usr/bin"), Path::new("/bin"), tool.as_path()])
                .unwrap();
        assert_eq!(joined, expected.to_string_lossy());
    }
}

async fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"])
        .await
        .unwrap();
    std::fs::write(dir.path().join("README"), "hi\n").unwrap();
    let ws = GitWorkspaces;
    assert!(ws.commit_all(dir.path(), "init").await.unwrap());
    dir
}

#[test]
fn tool_credits_are_taken_out_of_commit_messages() {
    let message = "fix: a thing\n\nWhy it was wrong.\n\n\
                   Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\n\
                   🤖 Generated with [Claude Code](https://claude.com/claude-code)\n\
                   Co-authored-by: Codex <codex@openai.com>\n";
    assert_eq!(
        without_ai_attribution(message),
        "fix: a thing\n\nWhy it was wrong.\n"
    );
    // A person's co-author stays.
    let kept = "feat: x\n\nCo-authored-by: Ana <ana@example.com>\n\
                Co-authored-by: Rex <rex@agents.crossagents.local>";
    assert_eq!(without_ai_attribution(kept), kept);
    // Text that only mentions a tool is not a credit.
    let mentions =
        "feat: show Claude accounts\n\n- strip lines like\n  Generated with Claude Code";
    assert_eq!(without_ai_attribution(mentions), mentions);
}

#[tokio::test]
async fn commits_are_the_repository_owners() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"])
        .await
        .unwrap();
    git(dir.path(), &["config", "user.name", "Wen"])
        .await
        .unwrap();
    git(dir.path(), &["config", "user.email", "wen@example.com"])
        .await
        .unwrap();
    assert!(author_args(dir.path()).await.is_empty());

    std::fs::write(dir.path().join("README"), "hi\n").unwrap();
    let ws = GitWorkspaces;
    ws.commit_all(dir.path(), "init").await.unwrap();
    ws.create_branch(dir.path(), "ca/run", "main")
        .await
        .unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    ws.commit_all(
        dir.path(),
        "task: a\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>",
    )
    .await
    .unwrap();
    git(dir.path(), &["checkout", "-q", "main"]).await.unwrap();
    ws.land(
        dir.path(),
        "main",
        "ca/run",
        LandMode::Merge,
        "land\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)",
    )
    .await
    .unwrap();

    let who = git(
        dir.path(),
        &["log", "--format=%an <%ae> %cn <%ce>", "main", "ca/run"],
    )
    .await
    .unwrap();
    for line in who.lines() {
        assert_eq!(line, "Wen <wen@example.com> Wen <wen@example.com>");
    }
    let bodies = git(dir.path(), &["log", "--format=%B", "main"])
        .await
        .unwrap();
    assert!(!bodies.contains("Claude"), "{bodies}");
}

#[tokio::test]
async fn creates_round_branch_in_existing_checkout_without_overwriting() {
    let repo = repo().await;
    let ws = GitWorkspaces;
    ws.create_branch(repo.path(), "round", "main")
        .await
        .unwrap();
    assert_eq!(ws.current_branch(repo.path()).await.unwrap(), "round");
    assert!(
        ws.create_branch(repo.path(), "round", "main")
            .await
            .is_err()
    );
    assert_eq!(ws.current_branch(repo.path()).await.unwrap(), "round");
}

#[tokio::test]
async fn each_worktree_builds_in_its_own_dir() {
    let (repo, other) = (repo().await, repo().await);
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    let ws = GitWorkspaces;
    let integration = worktree_path(&root, "ab12cd34", "integration");
    let task = worktree_path(&root, "ab12cd34", "auth");
    let sibling = worktree_path(&root, "ab12cd34", "api");
    let other_run = worktree_path(&root, "ff00ee11", "integration");
    let other_repo = worktree_path(&root, "99887766", "integration");
    ws.create(repo.path(), "ca/one", "main", &integration)
        .await
        .unwrap();
    ws.create(repo.path(), "ca/one-a", "ca/one", &task)
        .await
        .unwrap();
    ws.create(repo.path(), "ca/one-b", "ca/one", &sibling)
        .await
        .unwrap();
    ws.create(repo.path(), "ca/two", "main", &other_run)
        .await
        .unwrap();
    ws.create(other.path(), "ca/three", "main", &other_repo)
        .await
        .unwrap();

    let target = |cwd: &Path| worktree_dirs(&root, cwd).unwrap().1;
    let canon = dunce::canonicalize(&root).unwrap();
    let want = |run: &str, tree: &str| canon.join(run).join(SHARED_TARGETS).join(tree);
    // One per worktree: two tasks of one run, its checkout, and other runs never share.
    assert_eq!(target(&integration), want("ab12cd34", "integration"));
    assert_eq!(target(&task), want("ab12cd34", "auth"));
    assert_eq!(target(&sibling), want("ab12cd34", "api"));
    assert_eq!(target(&other_run), want("ff00ee11", "integration"));
    assert_eq!(target(&other_repo), want("99887766", "integration"));
    // The worker and the hub's checks in one checkout build together; a subdirectory too.
    std::fs::create_dir_all(task.join("src")).unwrap();
    assert_eq!(target(&task.join("src")), target(&task));
    // Build directories and the run's own directory are no checkouts.
    for cwd in [target(&task), root.join("ab12cd34")] {
        assert_eq!(worktree_dirs(&root, &cwd), None, "{}", cwd.display());
    }
}

/// Fills a build directory with `bytes` of "artefacts".
fn built(dir: &Path, bytes: usize) {
    std::fs::create_dir_all(dir.join("debug/deps")).unwrap();
    std::fs::write(dir.join("debug/deps/lib.rlib"), vec![0u8; bytes]).unwrap();
}

#[test]
fn a_build_directory_goes_when_its_checkout_does() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    let run = "ab12cd34";
    let (integration, task, gone) = (
        target_dir(&root, run, "integration"),
        target_dir(&root, run, "auth"),
        target_dir(&root, run, "gone"),
    );
    for dir in [&integration, &task, &gone] {
        built(dir, 10);
    }
    std::fs::create_dir_all(worktree_path(&root, run, "auth")).unwrap();
    std::fs::create_dir_all(worktree_path(&root, run, "integration")).unwrap();

    // `gone`'s checkout is not there any more; the others are.
    assert_eq!(
        prune_run_targets(&root, run, &std::collections::HashSet::new()),
        [(gone.clone(), 10)]
    );
    assert!(integration.exists() && task.exists());

    // Removing the run's checkout takes its own build directory and nothing else.
    std::fs::remove_dir_all(worktree_path(&root, run, "integration")).unwrap();
    assert_eq!(
        prune_run_targets(&root, run, &std::collections::HashSet::new()),
        [(integration.clone(), 10)]
    );
    assert!(task.exists(), "a task still builds there");
    assert!(integration.parent().unwrap().exists());
}

#[test]
fn a_finished_run_loses_every_build_directory_but_the_verifying_ones() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    let run = "ab12cd34";
    let (integration, task, verifying) = (
        target_dir(&root, run, "integration"),
        target_dir(&root, run, "auth"),
        target_dir(&root, run, "api"),
    );
    for dir in [&integration, &task, &verifying] {
        built(dir, 10);
    }
    // The checkouts are still there: a finished run's build dirs go regardless.
    std::fs::create_dir_all(worktree_path(&root, run, "integration")).unwrap();
    std::fs::create_dir_all(worktree_path(&root, run, "auth")).unwrap();

    let keep = std::collections::HashSet::from(["api".to_owned()]);
    let mut gone = remove_run_targets_except(&root, run, &keep);
    gone.sort();
    let mut want = vec![(task.clone(), 10), (integration.clone(), 10)];
    want.sort();
    assert_eq!(gone, want);
    assert!(verifying.exists(), "a tree being verified is kept");
    assert!(worktree_path(&root, run, "integration").exists());

    // Its checks done, the last one goes, and `targets` with it.
    assert_eq!(
        remove_run_targets_except(&root, run, &std::collections::HashSet::new()),
        [(verifying.clone(), 10)]
    );
    assert!(!verifying.parent().unwrap().exists());
    assert!(worktree_path(&root, run, "auth").exists());
}

#[test]
fn what_is_being_verified_is_kept_and_leftovers_go() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    let run = "ab12cd34";
    let verifying = target_dir(&root, run, "auth");
    let trash = target_dir(&root, run, ".trash-api-1");
    built(&verifying, 10);
    built(&trash, 10);
    // Its checkout is gone (a run cancelled mid-verification), the task still verifies.
    let keep = std::collections::HashMap::from([(
        run.to_owned(),
        std::collections::HashSet::from(["auth".to_owned()]),
    )]);
    assert!(prune_all_targets(&root, &keep).is_empty());
    assert!(verifying.exists(), "a check may still be writing there");
    assert!(!trash.exists(), "a leftover of an interrupted delete goes");
}

#[test]
fn the_build_cache_is_counted_and_a_missing_root_is_empty() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    built(&target_dir(&root, "ab12cd34", "auth"), 100);
    assert!(build_cache_size(&root) >= 100);
    assert_eq!(build_cache_size(&home.path().join("nowhere")), 0);
    assert!(
        prune_run_targets(&home.path().join("nowhere"), "x", &Default::default()).is_empty()
    );
}

#[tokio::test]
async fn worktree_commit_merge_cycle() {
    let repo = repo().await;
    let trees = tempfile::tempdir().unwrap();
    let ws = GitWorkspaces;
    assert_eq!(ws.current_branch(repo.path()).await.unwrap(), "main");

    let integration = trees.path().join("integration");
    ws.create(repo.path(), "ca/run", "main", &integration)
        .await
        .unwrap();
    let task = trees.path().join("task");
    ws.create(repo.path(), "ca/run-a", "ca/run", &task)
        .await
        .unwrap();

    assert!(!ws.commit_all(&task, "nothing").await.unwrap());
    std::fs::write(task.join("a.txt"), "a\n").unwrap();
    // What running the code left behind stays out of the commit.
    std::fs::create_dir_all(task.join("pkg/__pycache__")).unwrap();
    std::fs::write(task.join("pkg/__pycache__/a.cpython-314.pyc"), "x").unwrap();
    std::fs::write(task.join("b.pyc"), "x").unwrap();
    assert!(ws.commit_all(&task, "task a").await.unwrap());
    let files = git(&task, &["ls-files"]).await.unwrap();
    assert!(files.contains("a.txt") && !files.contains("pyc"), "{files}");
    std::fs::remove_dir_all(task.join("pkg")).unwrap();
    std::fs::remove_file(task.join("b.pyc")).unwrap();
    let stat = ws.diff_stat(&task, "ca/run").await.unwrap();
    assert!(stat.contains("a.txt"), "{stat}");
    // Uncommitted and new files show in the full diff.
    std::fs::write(task.join("b.txt"), "b\n").unwrap();
    let diff = ws.diff(&task, "ca/run", &[]).await.unwrap();
    assert!(diff.contains("+a") && diff.contains("b.txt"), "{diff}");
    let only_b = ws.diff(&task, "ca/run", &["b.txt".into()]).await.unwrap();
    assert!(!only_b.contains("a.txt"), "{only_b}");
    // Committed and new files alike, each once.
    let changed = ws.changed_files(&task, "ca/run").await.unwrap();
    assert_eq!(changed, ["a.txt", "b.txt"]);
    std::fs::remove_file(task.join("b.txt")).unwrap();

    ws.merge(&integration, "ca/run-a", "merge a").await.unwrap();
    assert!(integration.join("a.txt").exists());

    ws.remove(repo.path(), &task, Some("ca/run-a"))
        .await
        .unwrap();
    assert!(!task.exists());
}

#[tokio::test]
async fn conflicting_merge_is_aborted() {
    let repo = repo().await;
    let trees = tempfile::tempdir().unwrap();
    let ws = GitWorkspaces;
    let integration = trees.path().join("i");
    ws.create(repo.path(), "ca/r", "main", &integration)
        .await
        .unwrap();
    for (name, content) in [("x", "one\n"), ("y", "two\n")] {
        let path = trees.path().join(name);
        ws.create(repo.path(), &format!("ca/r-{name}"), "ca/r", &path)
            .await
            .unwrap();
        std::fs::write(path.join("README"), content).unwrap();
        ws.commit_all(&path, name).await.unwrap();
    }
    ws.merge(&integration, "ca/r-x", "x").await.unwrap();
    let err = ws.merge(&integration, "ca/r-y", "y").await.unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "{err}");
    assert!(err.to_string().contains("conflicts in:\nREADME"), "{err}");
    // The integration tree is clean again.
    let status = git(&integration, &["status", "--porcelain"]).await.unwrap();
    assert!(status.is_empty(), "{status}");
}

#[tokio::test]
async fn diff_stat_includes_uncommitted_and_untracked_changes() {
    let repo = repo().await;
    std::fs::write(repo.path().join("README"), "changed\n").unwrap();
    std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();
    let stat = GitWorkspaces.diff_stat(repo.path(), "HEAD").await.unwrap();
    assert!(stat.contains("README"), "{stat}");
    assert!(stat.contains("new.txt"), "{stat}");
}

#[tokio::test]
async fn landing_merges_or_squashes_and_respects_dirty_checkouts() {
    let repo = repo().await;
    let trees = tempfile::tempdir().unwrap();
    let ws = GitWorkspaces;
    let run = trees.path().join("run");
    ws.create(repo.path(), "ca/run", "main", &run)
        .await
        .unwrap();
    std::fs::write(run.join("new.txt"), "x\n").unwrap();
    std::fs::write(run.join("README"), "from the run\n").unwrap();
    ws.commit_all(&run, "work").await.unwrap();

    // An edit to a file the run changes too stops the land.
    std::fs::write(repo.path().join("README"), "edited\n").unwrap();
    let err = ws
        .land(repo.path(), "main", "ca/run", LandMode::Merge, "land")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("also changes") && err.to_string().contains("README"),
        "{err}"
    );
    git(repo.path(), &["checkout", "--", "README"])
        .await
        .unwrap();

    // So does an untracked file the run adds.
    std::fs::write(repo.path().join("new.txt"), "mine\n").unwrap();
    let err = ws
        .land(repo.path(), "main", "ca/run", LandMode::Merge, "land")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("new.txt"), "{err}");
    std::fs::remove_file(repo.path().join("new.txt")).unwrap();

    // Anything staged would go into the land commit.
    std::fs::write(repo.path().join("notes.md"), "draft\n").unwrap();
    git(repo.path(), &["add", "notes.md"]).await.unwrap();
    let err = ws
        .land(repo.path(), "main", "ca/run", LandMode::Squash, "land")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("staged"), "{err}");
    git(repo.path(), &["reset", "-q", "notes.md"])
        .await
        .unwrap();

    // Work elsewhere is no reason to wait, and it stays as it was, uncommitted.
    std::fs::write(repo.path().join("other.txt"), "base\n").unwrap();
    git(repo.path(), &["add", "other.txt"]).await.unwrap();
    let mut commit_other = FALLBACK_AUTHOR.to_vec();
    commit_other.extend(["commit", "-q", "-m", "other"]);
    git(repo.path(), &commit_other).await.unwrap();
    std::fs::write(repo.path().join("other.txt"), "mine, not committed\n").unwrap();
    let commit = ws
        .land(repo.path(), "main", "ca/run", LandMode::Squash, "land it")
        .await
        .unwrap();
    assert!(!commit.is_empty());
    assert!(repo.path().join("new.txt").exists());
    let log = git(repo.path(), &["log", "-1", "--format=%s"])
        .await
        .unwrap();
    assert_eq!(log, "land it");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("other.txt")).unwrap(),
        "mine, not committed\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("notes.md")).unwrap(),
        "draft\n"
    );
    let landed = git(repo.path(), &["show", "--name-only", "--format=", "HEAD"])
        .await
        .unwrap();
    assert!(
        !landed.contains("other.txt") && !landed.contains("notes.md"),
        "{landed}"
    );
}

#[tokio::test]
async fn landing_on_a_branch_that_is_not_checked_out() {
    let repo = repo().await;
    let trees = tempfile::tempdir().unwrap();
    let ws = GitWorkspaces;
    git(repo.path(), &["branch", "release"]).await.unwrap();
    let run = trees.path().join("run");
    ws.create(repo.path(), "ca/run", "release", &run)
        .await
        .unwrap();
    std::fs::write(run.join("r.txt"), "r\n").unwrap();
    ws.commit_all(&run, "work").await.unwrap();
    ws.land(repo.path(), "release", "ca/run", LandMode::Merge, "land")
        .await
        .unwrap();
    let files = git(repo.path(), &["ls-tree", "--name-only", "release"])
        .await
        .unwrap();
    assert!(files.contains("r.txt"), "{files}");
    // main's checkout did not move.
    assert!(!repo.path().join("r.txt").exists());
}

#[tokio::test]
async fn non_repo_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    assert!(GitWorkspaces.current_branch(dir.path()).await.is_err());
    assert!(!GitWorkspaces.versioned(dir.path()).await);
    // A repository without a commit is not one to branch from either.
    git(dir.path(), &["init", "-q"]).await.unwrap();
    assert!(!GitWorkspaces.versioned(dir.path()).await);
    assert!(GitWorkspaces.versioned(repo().await.path()).await);
}

#[tokio::test]
async fn in_place_never_touches_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("cv.md"),
        "me
",
    )
    .unwrap();
    let ws = InPlaceWorkspaces;
    ws.create(dir.path(), "b", "", dir.path()).await.unwrap();
    assert!(!ws.commit_all(dir.path(), "x").await.unwrap());
    assert!(ws.diff(dir.path(), "", &[]).await.is_err());
    ws.merge(dir.path(), "b", "m").await.unwrap();
    ws.remove(dir.path(), dir.path(), Some("b")).await.unwrap();
    assert!(dir.path().join("cv.md").exists());
}

#[test]
fn build_cache_size_does_not_traverse_symlinked_directories() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("worktrees");
    let target = target_dir(&root, "ab12cd34", "auth");
    built(&target, 10);

    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("big.bin"), vec![1u8; 100]).unwrap();
    let out_link = target.join("out_link");
    let self_loop = target.join("self_loop");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(outside.path(), &out_link).is_ok()
        && std::os::unix::fs::symlink(&target, &self_loop).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(outside.path(), &out_link).is_ok()
        && std::os::windows::fs::symlink_dir(&target, &self_loop).is_ok();
    #[cfg(not(any(unix, windows)))]
    let made = false;
    if !made {
        return;
    }

    assert_eq!(build_cache_size(&root), 10);
}
