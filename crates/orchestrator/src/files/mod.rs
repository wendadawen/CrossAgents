//! Reading a workspace's files without changing anything: which path a client's string names
//! (relative, absolute, or a symlink that leads out of the workspace), one directory of it,
//! and one file — from the working copy, or from what a git ref held.

mod repo;
mod scope;
#[cfg(test)]
mod tests;

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use crossagents_core::CoreError;
use crossagents_core::process::NoWindow;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub(crate) use repo::{changes, list_dir_at, read_file_at, search};
pub use scope::FilesScope;

/// Bytes of a file handed out at once; more is cut and flagged.
pub(crate) const CONTENT_LIMIT: usize = 1024 * 1024;

/// Most paths one `files/search` answers with.
pub(crate) const SEARCH_LIMIT: usize = 200;

/// Bytes looked at to tell text from binary.
const SNIFF: usize = 8 * 1024;

/// Most paths one `files/resolve` may carry.
pub(crate) const RESOLVE_LIMIT: usize = 200;

/// Why a file request was refused. The API answers 403, 404, 400 and 500 for these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// The path leads out of the workspace, through `..` or a symlink.
    Outside(String),
    /// Nothing of that name is there.
    NotFound(String),
    /// Not something the file API reads: a bad ref, `..` at a ref, a directory as content.
    BadRequest(String),
    /// The file system or git failed.
    Failed(String),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outside(what) => write!(f, "path is outside the workspace: {what}"),
            Self::NotFound(what) => write!(f, "not found: {what}"),
            Self::BadRequest(what) => write!(f, "{what}"),
            Self::Failed(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for FileError {}

impl From<CoreError> for FileError {
    fn from(err: CoreError) -> Self {
        match err {
            err @ CoreError::NotFound { .. } => Self::NotFound(err.to_string()),
            err @ CoreError::Conflict(_) => Self::BadRequest(err.to_string()),
            err => Self::Failed(err.to_string()),
        }
    }
}

/// What an entry of a workspace is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Symlink,
}

/// One entry of a directory listing; `path` is relative to the workspace root, with `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: Kind,
    pub size: Option<u64>,
    /// Matched by .gitignore (only listed with `all`).
    pub ignored: bool,
}

/// One directory of a workspace, as `files/tree` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub root: PathBuf,
    /// The directory listed, relative to the root ("" for the root).
    pub path: String,
    pub entries: Vec<Entry>,
}

/// A file's bytes, as the file API hands them out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// The whole file's size, not what was read.
    pub size: u64,
    pub binary: bool,
    pub truncated: bool,
    pub text: Option<String>,
}

impl Contents {
    /// `bytes` is what was read (at most [`CONTENT_LIMIT`]); `size` is the whole file's.
    fn new(size: u64, bytes: &[u8], truncated: bool) -> Self {
        let binary = !is_text(bytes);
        Self {
            size,
            binary,
            truncated,
            text: (!binary).then(|| String::from_utf8_lossy(bytes).into_owned()),
        }
    }
}

/// What git says changed at one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A new file, tracked or not.
    Added,
    /// Content changed, renamed, copied or conflicted.
    Modified,
    /// The working copy no longer has what the index does.
    Deleted,
}

/// One changed path of a working copy, relative to its workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeEntry {
    pub path: String,
    pub change: Change,
}

/// The files matching a name query across a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub paths: Vec<String>,
    /// There were more than [`SEARCH_LIMIT`] matches; only the first are here.
    pub truncated: bool,
}

/// One file of a workspace, as `files/content` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileView {
    pub root: PathBuf,
    pub path: String,
    /// Where the file is on disk; at a ref, where it would be.
    pub abs_path: PathBuf,
    pub contents: Contents,
}

/// A path that names something inside a workspace, as `files/resolve` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub path: String,
    pub abs_path: PathBuf,
    pub kind: Kind,
}

/// Whether `head` reads as text: UTF-8 without NUL, in its first [`SNIFF`] bytes. A
/// multi-byte character cut by the end of `head` does not make a file binary.
fn is_text(head: &[u8]) -> bool {
    let head = &head[..head.len().min(SNIFF)];
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        // An unexpected end of input is a character cut here, not a bad byte.
        Err(err) => err.error_len().is_none(),
    }
}

/// `path` as components for comparison: a drive as `C:`, a root as `""`.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::Prefix(prefix) => {
                Some(prefix.as_os_str().to_string_lossy().replace('\\', "/"))
            }
            Component::RootDir => Some(String::new()),
            Component::CurDir => None,
            Component::ParentDir => Some("..".to_owned()),
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        })
        .collect()
}

/// Whether two components name the same thing: Windows ignores case.
fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// `abs` relative to `root` with `/`, when it is inside it; Windows compares without case
/// and ignores a `\\?\` prefix.
pub fn rel_of(root: &Path, abs: &Path) -> Option<String> {
    let root = parts(root);
    let abs = parts(abs);
    if abs.len() < root.len() || !root.iter().zip(&abs).all(|(r, a)| same(r, a)) {
        return None;
    }
    Some(abs[root.len()..].join("/"))
}

/// Whether `input` (already with `/`) names an absolute path: a root, or a drive letter on
/// Windows (`C:/x`) — which is what a client pasting a Windows path sends.
pub(super) fn is_absolute(input: &str) -> bool {
    if input.starts_with('/') {
        return true;
    }
    if cfg!(windows) {
        let bytes = input.as_bytes();
        return bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
    }
    false
}

/// The workspace root as the file system names it; missing, it is not there to read.
pub(super) fn canonical_dir(dir: &Path) -> Result<PathBuf, FileError> {
    let abs = dunce::canonicalize(dir)
        .map_err(|_| FileError::NotFound(format!("no workspace at {}", dir.display())))?;
    if !abs.is_dir() {
        return Err(FileError::NotFound(format!(
            "no workspace at {}",
            dir.display()
        )));
    }
    Ok(abs)
}

/// The path `input` names inside the workspace at `root`: the canonical path and its place
/// relative to the root with `/`. A relative path is taken from the root, an absolute one
/// (POSIX, or Windows `C:\x` / `C:/x`) as it is; `\` counts as `/`. A path that leads out of
/// the root, through `..` or a symlink, is refused.
pub fn resolve_in_root(root: &Path, input: &str) -> Result<(PathBuf, String), FileError> {
    let root = canonical_dir(root)?;
    let path = input.replace('\\', "/");
    if path.contains('\0') {
        return Err(FileError::BadRequest(
            "the path contains a NUL byte".to_owned(),
        ));
    }
    let joined = if is_absolute(&path) {
        PathBuf::from(&path)
    } else {
        root.join(&path)
    };
    let abs = dunce::canonicalize(&joined)
        .map_err(|_| FileError::NotFound(format!("{input} in {}", root.display())))?;
    let rel = rel_of(&root, &abs).ok_or_else(|| FileError::Outside(input.to_owned()))?;
    // `.git` is never part of a workspace's files, not even by a path that names it.
    if rel.split('/').any(|part| part.eq_ignore_ascii_case(".git")) {
        return Err(FileError::NotFound(format!(
            "{input} is not part of the file API"
        )));
    }
    Ok((abs, rel))
}

/// The path inside a tree that `input` names for a read at a git ref: relative, with `/`,
/// without `..` (a ref holds one tree; there is nothing above it to read).
pub(crate) fn check_rel_for_ref(input: &str) -> Result<String, FileError> {
    let path = input.replace('\\', "/");
    if path.contains('\0') {
        return Err(FileError::BadRequest(
            "the path contains a NUL byte".to_owned(),
        ));
    }
    if is_absolute(&path) {
        return Err(FileError::Outside(path));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(FileError::BadRequest(format!(
                    "{input:?} has a `..` segment, and a ref holds one tree"
                )));
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

/// Checked before git sees it: a branch, tag or sha, never an option, a range or a path
/// (`--output=x`, `a..b`, `HEAD:file`).
pub(crate) fn check_ref(git_ref: &str) -> Result<(), FileError> {
    let name = git_ref.trim();
    let bad = |why: &str| FileError::BadRequest(format!("{git_ref:?} is not a ref to read: {why}"));
    if name.is_empty() {
        return Err(bad("it is empty"));
    }
    if name.len() > 256 {
        return Err(bad("it is too long"));
    }
    if name.starts_with('-') {
        return Err(bad("it starts with `-`"));
    }
    if name.starts_with('/') || name.ends_with('/') || name.ends_with('.') {
        return Err(bad(
            "a ref has no leading or trailing `/` and no trailing `.`",
        ));
    }
    if name.contains("..") || name.contains("//") || name.contains("@{") {
        return Err(bad("it is a range, not a ref"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./+@#".contains(c))
    {
        return Err(bad("it has characters no ref has"));
    }
    Ok(())
}

/// One directory of a working copy: `.git` never, what `.gitignore` hides only with `all`
/// (marked `ignored`). A directory outside a git repository filters nothing.
pub(super) async fn canonical_dir_async(dir: PathBuf) -> Result<PathBuf, FileError> {
    tokio::task::spawn_blocking(move || canonical_dir(&dir))
        .await
        .map_err(|e| FileError::Failed(format!("cannot resolve workspace: {e}")))?
}

pub(super) async fn resolve_in_root_async(
    root: PathBuf,
    input: String,
) -> Result<(PathBuf, String), FileError> {
    tokio::task::spawn_blocking(move || resolve_in_root(&root, &input))
        .await
        .map_err(|e| FileError::Failed(format!("cannot resolve path: {e}")))?
}

pub(crate) async fn list_dir(dir: &Path, rel: &str, all: bool) -> Result<Vec<Entry>, FileError> {
    let dir_owned = dir.to_path_buf();
    let rel_owned = rel.to_owned();
    let mut entries = tokio::task::spawn_blocking(move || list_dir_sync(&dir_owned, &rel_owned))
        .await
        .map_err(|e| FileError::Failed(format!("cannot read {}: {e}", dir.display())))??;
    if let Some(ignored) = ignored_in(dir, &entries).await {
        for entry in &mut entries {
            entry.ignored = ignored.contains(&entry.name);
        }
    }
    if !all {
        entries.retain(|entry| !entry.ignored);
    }
    sort_entries(&mut entries);
    Ok(entries)
}

fn list_dir_sync(dir: &Path, rel: &str) -> Result<Vec<Entry>, FileError> {
    if !dir.is_dir() {
        return Err(FileError::BadRequest(format!("{rel} is not a directory")));
    }
    let read = std::fs::read_dir(dir)
        .map_err(|e| FileError::Failed(format!("cannot read {}: {e}", dir.display())))?;
    let mut entries = Vec::new();
    for item in read {
        let item =
            item.map_err(|e| FileError::Failed(format!("cannot read {}: {e}", dir.display())))?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        // Symlink metadata: an entry that is a link is listed as one, whatever it points at
        // (reading through it is what the resolver refuses when it leads out).
        let meta = std::fs::symlink_metadata(item.path())
            .map_err(|e| FileError::Failed(format!("cannot read {name}: {e}")))?;
        let kind = if meta.is_symlink() {
            Kind::Symlink
        } else if meta.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        };
        entries.push(Entry {
            path: rel_path(rel, &name),
            name,
            kind,
            size: (kind == Kind::File).then_some(meta.len()),
            ignored: false,
        });
    }
    Ok(entries)
}

/// `rel` with `name` under it, with `/`.
pub(super) fn rel_path(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// Directories first, then by name.
pub(super) fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        (b.kind == Kind::Dir)
            .cmp(&(a.kind == Kind::Dir))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// The names of `entries` that `.gitignore` hides; `None` when `dir` is not in a git
/// repository (or git is not there), in which case nothing is hidden.
async fn ignored_in(dir: &Path, entries: &[Entry]) -> Option<std::collections::HashSet<String>> {
    if entries.is_empty() {
        return Some(std::collections::HashSet::new());
    }
    let mut child = Command::new(crossagents_core::process::git_program())
        .no_window()
        .args(["check-ignore", "--stdin"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let names: Vec<&str> = entries
        .iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| !name.contains('\n'))
        .collect();
    let mut input = names.join("\n");
    input.push('\n');
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes()).await.ok()?;
        // Dropping it closes the pipe, so git answers.
    }
    let output = child.wait_with_output().await.ok()?;
    // 0: some are ignored, 1: none; anything else is "not a repository".
    if !matches!(output.status.code(), Some(0) | Some(1)) {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line.trim_end_matches('/').to_owned())
            .collect(),
    )
}

/// Async wrapper for [`read_file`] off the Tokio worker threads.
pub(crate) async fn read_file_async(abs: PathBuf, rel: String) -> Result<Contents, FileError> {
    let rel_err = rel.clone();
    tokio::task::spawn_blocking(move || read_file(&abs, &rel))
        .await
        .map_err(|e| FileError::Failed(format!("cannot read {rel_err}: {e}")))?
}

/// A file of a working copy, its size from the file system.
pub(crate) fn read_file(abs: &Path, rel: &str) -> Result<Contents, FileError> {
    let meta = std::fs::metadata(abs).map_err(|_| FileError::NotFound(rel.to_owned()))?;
    if !meta.is_file() {
        return Err(FileError::BadRequest(format!(
            "{rel} is not a regular file"
        )));
    }
    let size = meta.len();
    let mut reader = std::fs::File::open(abs)
        .map_err(|e| FileError::Failed(format!("cannot read {rel}: {e}")))?
        .take(CONTENT_LIMIT as u64);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|e| FileError::Failed(format!("cannot read {rel}: {e}")))?;
    Ok(Contents::new(size, &bytes, size > CONTENT_LIMIT as u64))
}
