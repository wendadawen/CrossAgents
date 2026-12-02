use super::repo::{git, git_text, rel_at};
use super::scope::{agent_files_dir, run_files_dir};
use super::*;

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// A repository at `dir`, with `--file`, committed as `message`.
async fn commit(dir: &Path, message: &str) {
    assert!(
        matches!(git(dir, &["add", "-A"]).await, Ok(Some(_))),
        "cannot stage {message}"
    );
    let done = git(
        dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    )
    .await;
    assert!(matches!(done, Ok(Some(_))), "cannot commit {message}");
}

#[test]
fn paths_resolve_inside_the_root() {
    let dir = temp();
    std::fs::create_dir_all(dir.path().join("a")).unwrap();
    std::fs::write(dir.path().join("a/b.txt"), "hello\n").unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();

    let (abs, rel) = resolve_in_root(&root, "a/b.txt").unwrap();
    assert_eq!(rel, "a/b.txt");
    assert_eq!(abs, root.join("a").join("b.txt"));

    // An absolute path inside the root names the same file.
    let (_, rel) = resolve_in_root(&root, &abs.display().to_string()).unwrap();
    assert_eq!(rel, "a/b.txt");

    // The root itself is the empty path.
    let (abs, rel) = resolve_in_root(&root, "").unwrap();
    assert_eq!(rel, "");
    assert_eq!(abs, root);

    // A path that is not there is not found.
    assert!(matches!(
        resolve_in_root(&root, "a/nope.txt"),
        Err(FileError::NotFound(_))
    ));
}

#[test]
fn windows_style_paths_work() {
    let dir = temp();
    std::fs::create_dir_all(dir.path().join("a")).unwrap();
    std::fs::write(dir.path().join("a/b.txt"), "hi\n").unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();

    // Backslashes count as separator, the way a Windows client writes a path.
    let (_, rel) = resolve_in_root(&root, "a\\b.txt").unwrap();
    assert_eq!(rel, "a/b.txt");

    // A drive path (`C:/x`) is absolute, not taken from the root.
    let drive = root.display().to_string().replace('\\', "/");
    let (_, rel) = resolve_in_root(&root, &format!("{drive}/a/b.txt")).unwrap();
    assert_eq!(rel, "a/b.txt");
    assert!(resolve_in_root(&root, "C:\\definitely\\not\\here").is_err());
}

#[test]
fn escapes_are_refused() {
    let root = temp();
    let outside = temp();
    std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();
    let root_path = dunce::canonicalize(root.path()).unwrap();
    let name = outside
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // `..` out of the root, and an absolute path outside it.
    assert!(matches!(
        resolve_in_root(&root_path, &format!("../{name}/secret.txt")),
        Err(FileError::Outside(_))
    ));
    let abs = dunce::canonicalize(outside.path())
        .unwrap()
        .join("secret.txt");
    assert!(matches!(
        resolve_in_root(&root_path, &abs.display().to_string()),
        Err(FileError::Outside(_))
    ));
}

#[test]
fn a_symlink_out_of_the_root_is_refused() {
    let outside = temp();
    std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();
    let root = temp();
    let link = root.path().join("link.txt");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(outside.path().join("secret.txt"), &link).is_ok();
    #[cfg(windows)]
    let made =
        std::os::windows::fs::symlink_file(outside.path().join("secret.txt"), &link).is_ok();
    #[cfg(not(any(unix, windows)))]
    let made = false;
    // Creating a symlink needs a privilege Windows may not grant: skip then.
    if !made {
        return;
    }
    let root = dunce::canonicalize(root.path()).unwrap();
    assert!(matches!(
        resolve_in_root(&root, "link.txt"),
        Err(FileError::Outside(_))
    ));
}

#[test]
fn binary_files_have_no_text_and_large_ones_are_cut() {
    let text = Contents::new(6, b"hello\n", false);
    assert!(!text.binary && !text.truncated);
    assert_eq!(text.text.as_deref(), Some("hello\n"));

    // A NUL byte, or a byte that is not UTF-8, makes a file binary.
    assert!(Contents::new(3, b"a\0b", false).binary);
    assert!(Contents::new(2, &[0x61, 0xff], false).binary);
    assert!(Contents::new(3, b"a\0b", false).text.is_none());

    // A multi-byte character cut by the sniffed head is still text.
    let mut bytes = vec![b'a'; SNIFF - 1];
    bytes.extend_from_slice("é".as_bytes());
    assert!(!Contents::new(bytes.len() as u64, &bytes, false).binary);

    // A file past the limit is read as far as it goes and flagged.
    let dir = temp();
    let file = dir.path().join("big.txt");
    std::fs::write(&file, vec![b'x'; CONTENT_LIMIT + 10]).unwrap();
    let read = read_file(&file, "big.txt").unwrap();
    assert_eq!(read.size, (CONTENT_LIMIT + 10) as u64);
    assert!(read.truncated);
    assert_eq!(read.text.map(|text| text.len()), Some(CONTENT_LIMIT));

    // A directory is not a file to read.
    assert!(matches!(
        read_file(dir.path(), "dir"),
        Err(FileError::BadRequest(_))
    ));
}

#[tokio::test]
async fn gitignored_files_are_hidden_unless_all() {
    let dir = temp();
    assert!(git(dir.path(), &["init", "-q"]).await.is_ok());
    std::fs::write(dir.path().join(".gitignore"), "secret.txt\n").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "x\n").unwrap();
    std::fs::write(dir.path().join("shown.txt"), "x\n").unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();

    let listed = list_dir(dir.path(), "", false).await.unwrap();
    let names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
    // Directories first, then by name; .git never, the ignored file not at all.
    assert_eq!(names, ["sub", ".gitignore", "shown.txt"]);

    let all = list_dir(dir.path(), "", true).await.unwrap();
    let secret = all.iter().find(|entry| entry.name == "secret.txt").unwrap();
    assert!(secret.ignored);
    assert_eq!(secret.path, "secret.txt");
    assert!(!all.iter().any(|entry| entry.name == ".git"));

    // Not even by a path: the repository's own files stay out of the API.
    assert!(matches!(
        resolve_in_root(dir.path(), ".git/HEAD"),
        Err(FileError::NotFound(_))
    ));

    // Outside a repository nothing is hidden.
    let plain = temp();
    std::fs::write(plain.path().join("secret.txt"), "x\n").unwrap();
    let listed = list_dir(plain.path(), "", false).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].ignored);
}

#[tokio::test]
async fn files_read_from_a_ref() {
    let dir = temp();
    assert!(git(dir.path(), &["init", "-q", "-b", "main"]).await.is_ok());
    std::fs::write(dir.path().join("a.txt"), "first\n").unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/b.txt"), "b\n").unwrap();
    commit(dir.path(), "one").await;
    let one = git_text(dir.path(), &["rev-parse", "HEAD"])
        .await
        .unwrap()
        .unwrap();
    std::fs::write(dir.path().join("a.txt"), "second\n").unwrap();
    commit(dir.path(), "two").await;
    let root = dunce::canonicalize(dir.path()).unwrap();

    // The ref holds what it held, not what the working copy has now.
    let first = read_file_at(&root, &one, "a.txt").await.unwrap();
    assert_eq!(first.text.as_deref(), Some("first\n"));
    assert_eq!(first.size, 6);
    let (abs, rel) = resolve_in_root(&root, "a.txt").unwrap();
    assert_eq!(
        read_file(&abs, &rel).unwrap().text.as_deref(),
        Some("second\n")
    );

    let entries = list_dir_at(&root, &one, "").await.unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["sub", "a.txt"]);
    assert_eq!(entries[1].size, Some(6));

    // One directory of the tree.
    let sub = list_dir_at(&root, &one, "sub").await.unwrap();
    assert_eq!(sub[0].path, "sub/b.txt");
    assert_eq!(sub[0].kind, Kind::File);

    assert!(matches!(
        read_file_at(&root, &one, "nope.txt").await,
        Err(FileError::NotFound(_))
    ));
    assert!(matches!(
        read_file_at(&root, "no-such-ref", "a.txt").await,
        Err(FileError::NotFound(_))
    ));
    // A directory is no file, a file is no directory.
    assert!(matches!(
        read_file_at(&root, "HEAD", "sub").await,
        Err(FileError::BadRequest(_))
    ));
    assert!(matches!(
        list_dir_at(&root, "HEAD", "a.txt").await,
        Err(FileError::BadRequest(_))
    ));

    // Paths at a ref: no `..`, and an absolute path must be inside the root.
    assert_eq!(check_rel_for_ref("sub//b.txt").unwrap(), "sub/b.txt");
    assert!(matches!(
        check_rel_for_ref("../a.txt"),
        Err(FileError::BadRequest(_))
    ));
    assert!(matches!(
        check_rel_for_ref("/etc/passwd"),
        Err(FileError::Outside(_))
    ));
    let inside = root.join("sub/b.txt");
    assert_eq!(
        rel_at(&root, &inside.display().to_string()).unwrap(),
        "sub/b.txt"
    );
    let outside = temp();
    assert!(matches!(
        rel_at(&root, &outside.path().display().to_string()),
        Err(FileError::Outside(_))
    ));
}

#[test]
fn a_run_whose_integration_is_gone_offers_its_repository() {
    let repo = temp();
    let worktrees = temp();
    let integration = worktrees.path().join("run-1").join("integration");
    // Landed: the checkout was removed, the merge is in the repository.
    assert_eq!(run_files_dir(integration.clone(), repo.path()), repo.path());
    // While it is there, it is what the run offers.
    std::fs::create_dir_all(&integration).unwrap();
    assert_eq!(run_files_dir(integration.clone(), repo.path()), integration);
}

#[test]
fn an_agent_whose_workspace_is_gone_offers_its_home() {
    let home = temp();
    let worktrees = temp();
    let cwd = worktrees.path().join("task-1");
    let agent = crossagents_core::Agent {
        id: crossagents_core::AgentId::new(),
        name: "ada".into(),
        name_source: Default::default(),
        plugin: "mock".into(),
        driver: None,
        model: None,
        home: home.path().to_path_buf(),
        cwd: cwd.clone(),
        config: serde_json::json!({}),
        status: crossagents_core::AgentStatus::Idle,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        topic: None,
        archived_at: None,
    };
    assert_eq!(agent_files_dir(&agent), home.path());
    std::fs::create_dir_all(&cwd).unwrap();
    assert_eq!(agent_files_dir(&agent), cwd);
}

#[tokio::test]
async fn status_is_none_outside_a_repository() {
    let dir = temp();
    std::fs::write(dir.path().join("plain.txt"), "x\n").unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    // No repository, no error: the client simply shows no status.
    assert_eq!(changes(&root).await.unwrap(), None);
}

#[tokio::test]
async fn status_lists_added_modified_and_deleted_paths() {
    let dir = temp();
    assert!(git(dir.path(), &["init", "-q"]).await.is_ok());
    std::fs::write(dir.path().join("kept.txt"), "one\n").unwrap();
    std::fs::write(dir.path().join("gone.txt"), "bye\n").unwrap();
    commit(dir.path(), "one").await;

    std::fs::write(dir.path().join("kept.txt"), "two\n").unwrap();
    std::fs::remove_file(dir.path().join("gone.txt")).unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/new.txt"), "new\n").unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();

    let found = changes(&root).await.unwrap().unwrap();
    let by_path: Vec<(&str, Change)> = found
        .iter()
        .map(|entry| (entry.path.as_str(), entry.change))
        .collect();
    assert_eq!(
        by_path,
        [
            ("gone.txt", Change::Deleted),
            ("kept.txt", Change::Modified),
            ("sub/new.txt", Change::Added),
        ]
    );
}

#[tokio::test]
async fn status_is_relative_to_the_workspace() {
    let dir = temp();
    assert!(git(dir.path(), &["init", "-q"]).await.is_ok());
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/a.txt"), "one\n").unwrap();
    std::fs::write(dir.path().join("outside.txt"), "one\n").unwrap();
    commit(dir.path(), "one").await;
    std::fs::write(dir.path().join("sub/a.txt"), "two\n").unwrap();
    std::fs::write(dir.path().join("outside.txt"), "two\n").unwrap();
    let workspace = dunce::canonicalize(dir.path().join("sub")).unwrap();

    let found = changes(&workspace).await.unwrap().unwrap();
    let by_path: Vec<(&str, Change)> = found
        .iter()
        .map(|entry| (entry.path.as_str(), entry.change))
        .collect();
    // The rest of the repository is not part of this workspace.
    assert_eq!(by_path, [("a.txt", Change::Modified)]);
}

#[tokio::test]
async fn search_finds_files_across_the_workspace() {
    let dir = temp();
    assert!(git(dir.path(), &["init", "-q"]).await.is_ok());
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::create_dir_all(dir.path().join("crates/cli/src")).unwrap();
    std::fs::write(dir.path().join("docs/one.md"), "# one\n").unwrap();
    std::fs::write(dir.path().join("crates/cli/src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.path().join(".gitignore"), "/target\n").unwrap();
    commit(dir.path(), "one").await;

    // Untracked files are found too; ignored ones only with `all`.
    std::fs::write(dir.path().join("docs/two.md"), "# two\n").unwrap();
    std::fs::create_dir_all(dir.path().join("target")).unwrap();
    std::fs::write(dir.path().join("target/blob.md"), "no\n").unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();

    let md = search(&root, ".md", false).await.unwrap();
    assert_eq!(md.paths, ["docs/one.md", "docs/two.md"]);
    assert!(!md.truncated);

    let all = search(&root, "blob", true).await.unwrap();
    assert_eq!(all.paths, ["target/blob.md"]);

    // Matching is by path, case-insensitively, across folders that were never opened.
    let cli = search(&root, "CLI/SRC", false).await.unwrap();
    assert_eq!(cli.paths, ["crates/cli/src/main.rs"]);

    // An empty query is no request, not a listing of the whole workspace.
    assert!(search(&root, "  ", false).await.unwrap().paths.is_empty());
}

#[tokio::test]
async fn search_does_not_leave_the_root() {
    let outside = temp();
    std::fs::write(outside.path().join("secret.md"), "secret\n").unwrap();
    let root = temp();
    std::fs::write(root.path().join("inside.md"), "ok\n").unwrap();
    let link = root.path().join("linked");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(outside.path(), &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(outside.path(), &link).is_ok();
    #[cfg(not(any(unix, windows)))]
    let made = false;
    if !made {
        return;
    }
    let root = dunce::canonicalize(root.path()).unwrap();
    // The symlink is not followed, so nothing outside is listed.
    let found = search(&root, "secret", false).await.unwrap();
    assert!(found.paths.is_empty());
    // Reading it by path is still refused.
    assert!(matches!(
        resolve_in_root(&root, "linked/secret.md"),
        Err(FileError::Outside(_))
    ));
}

#[tokio::test]
async fn list_dir_reports_symlinks_and_survives_dangling_symlinks() {
    let dir = temp();
    std::fs::write(dir.path().join("real.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    let link_dir = dir.path().join("link_dir");
    let dangling = dir.path().join("broken_link");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(dir.path().join("sub"), &link_dir).is_ok()
        && std::os::unix::fs::symlink(dir.path().join("missing"), &dangling).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(dir.path().join("sub"), &link_dir).is_ok()
        && std::os::windows::fs::symlink_file(dir.path().join("missing"), &dangling).is_ok();
    #[cfg(not(any(unix, windows)))]
    let made = false;
    if !made {
        return;
    }

    let entries = list_dir(dir.path(), "", false).await.unwrap();
    let find = |name: &str| -> Kind { entries.iter().find(|e| e.name == name).unwrap().kind };
    let size = |name: &str| -> Option<u64> { entries.iter().find(|e| e.name == name).unwrap().size };
    assert_eq!(find("sub"), Kind::Dir);
    assert_eq!(find("real.txt"), Kind::File);
    assert_eq!(size("real.txt"), Some(6));
    assert_eq!(find("link_dir"), Kind::Symlink);
    assert_eq!(size("link_dir"), None);
    assert_eq!(find("broken_link"), Kind::Symlink);
    assert_eq!(size("broken_link"), None);
}
