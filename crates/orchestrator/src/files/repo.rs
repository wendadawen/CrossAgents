use std::path::Path;
use std::process::Stdio;

use crossagents_core::process::NoWindow;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::{
    CONTENT_LIMIT, Change, ChangeEntry, Contents, Entry, FileError, Kind, SEARCH_LIMIT, Search,
    check_ref, check_rel_for_ref, is_absolute, rel_of, rel_path, sort_entries,
};

/// The workspace's uncommitted changes, relative to its root; `None` outside a git
/// repository (or when git is not there), where there is nothing to show.
pub(crate) async fn changes(root: &Path) -> Result<Option<Vec<ChangeEntry>>, FileError> {
    let prefix = match git_text(root, &["rev-parse", "--show-prefix"]).await {
        Ok(Some(prefix)) => prefix,
        Ok(None) => return Ok(None),
        // `git` says so when the directory is not inside a repository.
        Err(FileError::BadRequest(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let Some(out) = git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .await?
    else {
        return Ok(Some(Vec::new()));
    };
    let fields: Vec<&[u8]> = out
        .split(|byte| *byte == 0)
        .filter(|f| !f.is_empty())
        .collect();
    let mut found = std::collections::BTreeMap::new();
    let mut i = 0;
    while i < fields.len() {
        let field = fields[i];
        i += 1;
        if field.len() < 4 {
            continue;
        }
        let code = &field[..2];
        let path = String::from_utf8_lossy(&field[3..]).replace('\\', "/");
        // A rename or copy carries its old path as the next record.
        if code.contains(&b'R') || code.contains(&b'C') {
            i += 1;
        }
        let Some(rel) = workspace_path(&path, &prefix) else {
            continue;
        };
        if rel.split('/').any(|part| part.eq_ignore_ascii_case(".git")) {
            continue;
        }
        found.insert(rel, change_of(code));
    }
    Ok(Some(
        found
            .into_iter()
            .map(|(path, change)| ChangeEntry { path, change })
            .collect(),
    ))
}

/// `path` (relative to the repository root) inside the workspace `prefix` names; `None`
/// for another part of the repository.
fn workspace_path(path: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(path.trim_start_matches('/').to_owned());
    }
    path.strip_prefix(prefix)
        .map(str::to_owned)
        .filter(|rel| !rel.is_empty())
}

fn change_of(code: &[u8]) -> Change {
    if code == b"??" || code.contains(&b'A') {
        Change::Added
    } else if code.contains(&b'D') {
        Change::Deleted
    } else {
        Change::Modified
    }
}

/// The workspace's files whose path contains `query`, case-insensitively, across every
/// directory (not only what a client loaded). At most [`SEARCH_LIMIT`].
pub(crate) async fn search(root: &Path, query: &str, all: bool) -> Result<Search, FileError> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Search {
            paths: Vec::new(),
            truncated: false,
        });
    }
    let paths = git_names(root, all).await?;
    let root_owned = root.to_path_buf();
    let mut paths = tokio::task::spawn_blocking(move || -> Result<Vec<String>, FileError> {
        let mut paths = match paths {
            Some(paths) => paths,
            None => walk_names(&root_owned)?,
        };
        paths.retain(|path| is_regular_file(&root_owned, path));
        Ok(paths)
    })
    .await
    .map_err(|e| FileError::Failed(format!("cannot search {}: {e}", root.display())))??;
    paths.sort();
    paths.dedup();
    paths.retain(|path| path.to_lowercase().contains(&needle));
    let truncated = paths.len() > SEARCH_LIMIT;
    paths.truncate(SEARCH_LIMIT);
    Ok(Search { paths, truncated })
}

/// The paths git knows in the workspace (tracked and untracked); `None` outside a
/// repository, where the caller walks the file system instead.
async fn git_names(root: &Path, all: bool) -> Result<Option<Vec<String>>, FileError> {
    let found = match git(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .await
    {
        Ok(found) => found,
        Err(FileError::BadRequest(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let Some(out) = found else {
        return Ok(Some(Vec::new()));
    };
    let mut paths = nul_paths(&out);
    if all
        && let Ok(Some(out)) = git(
            root,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
            ],
        )
        .await
    {
        paths.extend(nul_paths(&out));
    }
    Ok(Some(paths))
}

fn nul_paths(out: &[u8]) -> Vec<String> {
    out.split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(|field| String::from_utf8_lossy(field).replace('\\', "/"))
        .collect()
}

fn is_regular_file(root: &Path, rel: &str) -> bool {
    rel.split('/')
        .all(|part| !part.is_empty() && part != ".git")
        && std::fs::symlink_metadata(root.join(rel))
            .map(|meta| meta.is_file())
            .unwrap_or(false)
}

/// Every regular file under `root`, without following symlinks (so a link out of the
/// workspace cannot bring its target in).
fn walk_names(root: &Path) -> Result<Vec<String>, FileError> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let read = std::fs::read_dir(&dir)
            .map_err(|e| FileError::Failed(format!("cannot read {}: {e}", dir.display())))?;
        for item in read {
            let item =
                item.map_err(|e| FileError::Failed(format!("cannot read {}: {e}", dir.display())))?;
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| FileError::Failed(format!("cannot read {}: {e}", path.display())))?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(out)
}

/// One directory of `git_ref`'s tree; everything in a tree is tracked, so nothing is hidden.
pub(crate) async fn list_dir_at(root: &Path, git_ref: &str, rel: &str) -> Result<Vec<Entry>, FileError> {
    let commit = commit_of(root, git_ref).await?;
    let spec = tree_spec(&commit, rel);
    let kind = git_text(root, &["cat-file", "-t", &spec])
        .await?
        .ok_or_else(|| FileError::NotFound(format!("no {rel} at {git_ref}")))?;
    if kind != "tree" {
        return Err(FileError::BadRequest(format!(
            "{rel} is not a directory at {git_ref}"
        )));
    }
    let out = git(root, &["ls-tree", "-z", "-l", &spec])
        .await?
        .ok_or_else(|| FileError::NotFound(format!("no {rel} at {git_ref}")))?;
    let mut entries = Vec::new();
    for record in out.split(|byte| *byte == 0).filter(|r| !r.is_empty()) {
        let record = String::from_utf8_lossy(record);
        let Some((head, name)) = record.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = head.split_whitespace().collect();
        let [mode, _, _, size] = fields.as_slice() else {
            continue;
        };
        let kind = match *mode {
            "120000" => Kind::Symlink,
            "040000" | "160000" => Kind::Dir,
            _ => Kind::File,
        };
        entries.push(Entry {
            path: rel_path(rel, name),
            name: name.to_owned(),
            kind,
            size: if kind == Kind::File {
                size.parse::<u64>().ok()
            } else {
                None
            },
            ignored: false,
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// A file at `git_ref`, its size from the tree; the content itself is cut at
/// [`CONTENT_LIMIT`].
pub(crate) async fn read_file_at(root: &Path, git_ref: &str, rel: &str) -> Result<Contents, FileError> {
    let commit = commit_of(root, git_ref).await?;
    if rel.is_empty() {
        return Err(FileError::BadRequest(
            "the workspace root is a directory".to_owned(),
        ));
    }
    let spec = format!("{commit}:{rel}");
    let missing = || FileError::NotFound(format!("no {rel} at {git_ref}"));
    let kind = git_text(root, &["cat-file", "-t", &spec])
        .await?
        .ok_or_else(missing)?;
    if kind != "blob" {
        return Err(FileError::BadRequest(format!(
            "{rel} is not a regular file at {git_ref}"
        )));
    }
    let size = git_text(root, &["cat-file", "-s", &spec])
        .await?
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(missing)?;
    let bytes = blob(root, &spec, size).await?;
    Ok(Contents::new(size, &bytes, size > CONTENT_LIMIT as u64))
}

/// `<commit>:` is the commit's root tree; `<commit>:<rel>` the tree of a directory in it.
fn tree_spec(commit: &str, rel: &str) -> String {
    format!("{commit}:{rel}")
}

/// Runs git in `dir`: its stdout, or `None` when it says no (exit 1, or a path that is not
/// in the tree). Outside a repository that is the request's fault, not a failure.
pub(super) async fn git(dir: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, FileError> {
    let output = Command::new(crossagents_core::process::git_program())
        .no_window()
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| FileError::Failed(format!("cannot run git: {e}")))?;
    if output.status.success() {
        return Ok(Some(output.stdout));
    }
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.contains("not a git repository") {
        return Err(FileError::BadRequest(format!(
            "{} is not in a git repository",
            dir.display()
        )));
    }
    // A spec that names nothing in a tree is an answer, not a failure.
    if stderr.contains("does not exist") || stderr.contains("Not a valid object name") {
        return Ok(None);
    }
    Err(FileError::Failed(format!(
        "git {} failed: {stderr}",
        args.join(" ")
    )))
}

/// [`git`] as trimmed text.
pub(super) async fn git_text(dir: &Path, args: &[&str]) -> Result<Option<String>, FileError> {
    Ok(git(dir, args)
        .await?
        .map(|out| String::from_utf8_lossy(&out).trim().to_owned()))
}

/// The commit a checked ref names.
async fn commit_of(root: &Path, git_ref: &str) -> Result<String, FileError> {
    check_ref(git_ref)?;
    let spec = format!("{git_ref}^{{commit}}");
    git_text(root, &["rev-parse", "--verify", "-q", &spec])
        .await?
        .filter(|sha| !sha.is_empty())
        .ok_or_else(|| FileError::NotFound(format!("no commit named {git_ref}")))
}

/// The first [`CONTENT_LIMIT`] bytes of a blob (all of it when smaller); `size` is what
/// `cat-file -s` said.
async fn blob(root: &Path, spec: &str, size: u64) -> Result<Vec<u8>, FileError> {
    let mut child = Command::new(crossagents_core::process::git_program())
        .no_window()
        .args(["cat-file", "blob", spec])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| FileError::Failed(format!("cannot run git: {e}")))?;
    let Some(stdout) = child.stdout.take() else {
        return Err(FileError::Failed("cannot read git's output".to_owned()));
    };
    let mut bytes = Vec::new();
    let read = stdout
        .take(CONTENT_LIMIT as u64)
        .read_to_end(&mut bytes)
        .await;
    if size > CONTENT_LIMIT as u64 {
        // What was read is all that is handed out; stop git writing the rest.
        let _ = child.kill().await;
        read.map_err(|e| FileError::Failed(format!("cannot read {spec}: {e}")))?;
        return Ok(bytes);
    }
    let status = child
        .wait()
        .await
        .map_err(|e| FileError::Failed(format!("cannot read {spec}: {e}")))?;
    read.map_err(|e| FileError::Failed(format!("cannot read {spec}: {e}")))?;
    if !status.success() {
        return Err(FileError::NotFound(format!("no {spec}")));
    }
    Ok(bytes)
}

/// The path a read at `git_ref` names: relative, or absolute inside the root.
pub(super) fn rel_at(root: &Path, input: &str) -> Result<String, FileError> {
    let path = input.replace('\\', "/");
    if path.split('/').any(|part| part == "..") {
        return Err(FileError::BadRequest(format!(
            "{input:?} has a `..` segment, and a ref holds one tree"
        )));
    }
    if path.contains('\0') {
        return Err(FileError::BadRequest(
            "the path contains a NUL byte".to_owned(),
        ));
    }
    if is_absolute(&path) {
        return rel_of(root, Path::new(&path)).ok_or_else(|| FileError::Outside(input.to_owned()));
    }
    check_rel_for_ref(&path)
}
