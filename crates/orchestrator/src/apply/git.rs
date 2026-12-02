use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crossagents_core::CoreError;
use crossagents_core::process::NoWindow;

use crate::workspace::NEVER_ADDED;

use super::Op;

/// Bytes of conflict detail a refusal reports.
const CONFLICT_DETAIL: usize = 4_000;

/// An index entry as `ls-tree` shows it.
pub(super) struct Entry {
    pub(super) oid: String,
    pub(super) mode: String,
}

impl Entry {
    /// Whether the mode the working tree got is the one planned. Windows has no executable
    /// bit for git to see, so there 100644 and 100755 are the same entry.
    pub(super) fn mode_ok(&self, want: &str) -> bool {
        if cfg!(windows) {
            matches!(
                (self.mode.as_str(), want),
                ("100644" | "100755", "100644" | "100755")
            )
        } else {
            self.mode == want
        }
    }
}

/// The tree git would record for `dir` now, built in an index of its own.
///
/// The index is seeded from the person's (a byte copy, never written): it carries the stat
/// cache, so an apply over a large repository need not hash every file for every step.
pub(super) async fn current_tree(dir: &Path) -> Result<String, CoreError> {
    let index = Scratch::file("apply-index");
    let path = index.path();
    // Only at the repository's top: below it, the person's index carries content outside
    // the workspace, which is not part of what this run's result is compared with.
    let at_top = prefix_of(dir)
        .await
        .map(|prefix| prefix.is_empty())
        .unwrap_or(false);
    let seeded = at_top
        && match real_index(dir).await {
            Some(real) => tokio::fs::copy(real, path).await.is_ok(),
            None => false,
        };
    if !seeded {
        git(dir, &["read-tree", "HEAD"], Some(path)).await?;
    }
    let mut add = vec!["add", "-A", "--", "."];
    add.extend(NEVER_ADDED);
    if let Err(err) = git(dir, &add, Some(path)).await {
        if !seeded {
            return Err(err);
        }
        // A copied index the hub could not use (the person was writing it at that moment):
        // start from the commit instead.
        git(dir, &["read-tree", "HEAD"], Some(path)).await?;
        git(dir, &add, Some(path)).await?;
    }
    Ok(git(dir, &["write-tree"], Some(path))
        .await?
        .trim()
        .to_owned())
}

/// Where `dir`'s real index is, if it has one.
async fn real_index(dir: &Path) -> Option<PathBuf> {
    let out = git(dir, &["rev-parse", "--git-path", "index"], None)
        .await
        .ok()?;
    let path = PathBuf::from(out.trim());
    Some(if path.is_absolute() {
        path
    } else {
        dir.join(path)
    })
}

pub(super) enum Merged {
    Tree(String),
    Conflicts(Vec<String>),
}

/// The three-way merge of the directory with the integration result, base `base`.
pub(super) async fn merge_trees(
    dir: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Result<Merged, CoreError> {
    let out = run(
        dir,
        &[
            "merge-tree",
            "--write-tree",
            "-z",
            "--name-only",
            "--no-messages",
            &format!("--merge-base={base}"),
            ours,
            theirs,
        ],
    )
    .await?;
    match out.code {
        0 => Ok(Merged::Tree(first_field(&out.stdout))),
        1 => {
            let mut fields = out.stdout.split(|b| *b == 0).map(bytes);
            let _tree = fields.next();
            Ok(Merged::Conflicts(
                fields.filter(|p| !p.is_empty()).collect(),
            ))
        }
        _ => Err(CoreError::Conflict(format!(
            "cannot merge the workers' result ({theirs}) with {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// The changed paths between `from` and `to`, with their content before and after.
pub(super) async fn ops_between(dir: &Path, prefix: &str, from: &str, to: &str) -> Result<Vec<Op>, CoreError> {
    let out = git(
        dir,
        &["diff-tree", "-r", "-z", "--no-renames", "--raw", from, to],
        None,
    )
    .await?;
    let fields: Vec<&str> = out.split('\0').collect();
    let mut ops = Vec::new();
    let mut i = 0;
    while i < fields.len() {
        let header = fields[i].trim();
        i += 1;
        if header.is_empty() {
            continue;
        }
        let path = match fields.get(i) {
            Some(path) => (*path).to_owned(),
            None => break,
        };
        i += 1;
        let Some(rest) = header.strip_prefix(':') else {
            continue;
        };
        let parts: Vec<&str> = rest.split(' ').collect();
        if parts.len() < 5 {
            continue;
        }
        let (old_mode, new_mode, old_sha, new_sha, status) =
            (parts[0], parts[1], parts[2], parts[3], parts[4]);
        if !path.starts_with(prefix) {
            return Err(CoreError::Conflict(format!(
                "the workers' result changes {path}, which is outside {}; it was not applied",
                dir.display()
            )));
        }
        let deleted = status.starts_with('D');
        let added = old_mode == "000000";
        ops.push(Op {
            before: (!added).then(|| old_sha.to_owned()),
            after: (!deleted).then(|| new_sha.to_owned()),
            mode: new_mode.to_owned(),
            mode_only: !deleted && !added && old_sha == new_sha && old_mode != new_mode,
            path,
        });
    }
    Ok(ops)
}

/// Writes every op into `dir`: filtered contents first staged with `checkout-index`, then
/// moved into place; deletions are removed last.
pub(super) async fn write_ops(dir: &Path, prefix: &str, merged: &str, ops: &[Op]) -> Result<(), CoreError> {
    let stage = Scratch::dir("apply-stage");
    let index = Scratch::file("apply-out-index");
    git(dir, &["read-tree", merged], Some(index.path())).await?;
    let mut writes: Vec<(&Op, String)> = ops
        .iter()
        .filter(|op| op.after.is_some())
        .map(|op| {
            (
                op,
                op.path.strip_prefix(prefix).unwrap_or(&op.path).to_owned(),
            )
        })
        .collect();
    // `checkout-index` writes every path's *filtered* content (eol conversion, smudge
    // filters), exactly as a checkout would; batching keeps the command line short. Paths
    // are relative to the workspace, as the command reads them, not to the repository.
    for batch in writes.chunks_mut(100) {
        let prefix_arg = format!(
            "--prefix={}/",
            stage.path().display().to_string().replace('\\', "/")
        );
        let mut args = vec!["checkout-index", "-f", "-q", &prefix_arg, "--"];
        args.extend(batch.iter().map(|(_, rel)| rel.as_str()));
        git(dir, &args, Some(index.path())).await?;
    }
    for op in ops {
        let rel = op.path.strip_prefix(prefix).unwrap_or(&op.path);
        let dest = dir.join(rel);
        match &op.after {
            None => match tokio::fs::remove_file(&dest).await {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(CoreError::Storage(format!(
                        "cannot remove {}: {err}",
                        dest.display()
                    )));
                }
            },
            Some(_) => {
                // The prefix is joined to the repository-relative path, whatever the
                // argument was read as.
                let staged = stage.path().join(&op.path);
                place(&staged, &dest).await?;
            }
        }
    }
    Ok(())
}

/// Moves one staged file into the working tree, replacing what is there. A cross-device
/// temporary directory (Windows) falls back to copying the bytes and the permission bits.
async fn place(staged: &Path, dest: &Path) -> Result<(), CoreError> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|err| CoreError::Storage(err.to_string()))?;
    }
    match tokio::fs::symlink_metadata(dest).await {
        Ok(meta) if meta.is_dir() => {
            return Err(CoreError::Conflict(format!(
                "{} is a directory where the workers' result has a file; nothing was written",
                dest.display()
            )));
        }
        Ok(_) => {
            tokio::fs::remove_file(dest).await.map_err(|err| {
                CoreError::Storage(format!("cannot replace {}: {err}", dest.display()))
            })?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(CoreError::Storage(err.to_string())),
    }
    match tokio::fs::rename(staged, dest).await {
        Ok(()) => Ok(()),
        // Different volumes on Windows: copy the bytes and permissions, then drop the stage.
        Err(_) => {
            let bytes = tokio::fs::read(staged).await.map_err(|err| {
                CoreError::Storage(format!("cannot read {}: {err}", staged.display()))
            })?;
            tokio::fs::write(dest, bytes).await.map_err(|err| {
                CoreError::Storage(format!("cannot write {}: {err}", dest.display()))
            })?;
            if let Ok(meta) = tokio::fs::metadata(staged).await {
                let _ = tokio::fs::set_permissions(dest, meta.permissions()).await;
            }
            let _ = tokio::fs::remove_file(staged).await;
            Ok(())
        }
    }
}

/// Paths whose content differs between two trees.
pub(super) async fn changed_between(dir: &Path, from: &str, to: &str) -> Result<Vec<String>, CoreError> {
    Ok(git(
        dir,
        &[
            "-c",
            "core.quotePath=false",
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            from,
            to,
        ],
        None,
    )
    .await?
    .split('\0')
    .filter(|p| !p.is_empty())
    .map(str::to_owned)
    .collect())
}

/// Every blob in a tree, by repository-relative path.
pub(super) async fn entries(dir: &Path, tree: &str) -> Result<BTreeMap<String, Entry>, CoreError> {
    let out = git(dir, &["ls-tree", "-r", "--full-tree", "-z", tree], None).await?;
    let mut map = BTreeMap::new();
    for record in out.split('\0').filter(|r| !r.is_empty()) {
        let Some((head, path)) = record.split_once('\t') else {
            continue;
        };
        let mut parts = head.split(' ');
        let mode = parts.next().unwrap_or_default().to_owned();
        let _kind = parts.next();
        let oid = parts.next().unwrap_or_default().to_owned();
        map.insert(path.to_owned(), Entry { oid, mode });
    }
    Ok(map)
}

/// What the workers changed in the conflicting paths, cut to [`CONFLICT_DETAIL`].
pub(super) async fn worker_diff(dir: &Path, base: &str, result: &str, files: &[String]) -> String {
    if files.is_empty() {
        return String::new();
    }
    // From the repository's top: the paths a tree names are relative to it, not to the
    // workspace when the workspace is a directory below.
    let top = git(dir, &["rev-parse", "--show-toplevel"], None)
        .await
        .map(|top| top.trim().to_owned())
        .unwrap_or_else(|_| dir.display().to_string());
    let mut args = vec![
        "-C",
        &top,
        "diff",
        "--no-color",
        "--no-ext-diff",
        base,
        result,
        "--",
    ];
    args.extend(files.iter().map(String::as_str));
    let mut text = git(dir, &args, None).await.unwrap_or_default();
    if text.len() > CONFLICT_DETAIL {
        let mut end = CONFLICT_DETAIL;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n…");
    }
    text
}

/// The workspace's path inside its repository (`""` at the top): tree paths are relative to
/// the repository, the files to the workspace.
pub(super) async fn prefix_of(dir: &Path) -> Result<String, CoreError> {
    Ok(git(dir, &["rev-parse", "--show-prefix"], None)
        .await?
        .trim()
        .to_owned())
}

struct Output {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn run(dir: &Path, args: &[&str]) -> Result<Output, CoreError> {
    let out = command(dir, args, None)
        .output()
        .await
        .map_err(|err| CoreError::Agent(format!("cannot run git in {}: {err}", dir.display())))?;
    Ok(Output {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: out.stderr,
    })
}

pub(super) async fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String, CoreError> {
    let out = command(dir, args, index)
        .output()
        .await
        .map_err(|err| CoreError::Agent(format!("cannot run git in {}: {err}", dir.display())))?;
    if !out.status.success() {
        return Err(CoreError::Conflict(format!(
            "git {} in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn command(dir: &Path, args: &[&str], index: Option<&Path>) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(crossagents_core::process::git_program());
    command.no_window().args(args).current_dir(dir);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    command
}

fn bytes(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

fn first_field(stdout: &[u8]) -> String {
    let end = stdout.iter().position(|b| *b == 0).unwrap_or(stdout.len());
    String::from_utf8_lossy(&stdout[..end]).trim().to_owned()
}

/// A temporary file or directory, gone when the apply step ends.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn file(kind: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "crossagents-{kind}-{}-{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        )))
    }

    pub(super) fn dir(kind: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "crossagents-{kind}-{}-{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::create_dir_all(&path);
        Self(path)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("tmp.lock"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
