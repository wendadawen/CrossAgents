use std::path::Path;

use chrono::{DateTime, Utc};
use crossagents_core::process::NoWindow;
use tokio::process::Command;

use crate::graph::{GRAPH_LIMIT, GRAPH_MAX, valid_sha};

use super::{
    Branch, Branches, CommitDetail, FileState, GitError, RepoGraph, RepoRef, RepoRefKind,
    Status, StatusEntry,
};

struct Outcome {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Runs git in `dir`; a git that says no is an outcome, not an error. Optional locks are
/// off, so even `status` writes nothing into the repository.
async fn run_git(dir: &Path, args: &[&str]) -> Result<Outcome, GitError> {
    let output = Command::new(crossagents_core::process::git_program())
        .no_window()
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| GitError::Failed(format!("cannot run git: {e}")))?;
    Ok(Outcome {
        ok: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

/// Whether `dir` is inside a git repository.
pub(super) async fn is_repo(dir: &Path) -> Result<bool, GitError> {
    Ok(run_git(dir, &["rev-parse", "--git-dir"]).await?.ok)
}

/// Whether `input` names an absolute path: a root, or a drive letter on Windows
/// (`C:/x`), which is what a client pasting a Windows path sends.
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

/// A field of a `-z` record, without the newline a non-`-z` git would have written.
fn field(text: &str) -> &str {
    text.trim_end_matches(['\n', '\r'])
}

/// A non-empty field, as an `Option`.
fn non_empty(text: &str) -> Option<String> {
    let text = field(text).trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The commit HEAD names; `None` in a repository without commits (or a detached HEAD).
async fn head_commit(dir: &Path) -> Result<Option<String>, GitError> {
    let out = run_git(dir, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).await?;
    Ok(non_empty(&out.stdout).filter(|_| out.ok))
}

/// The branch HEAD is on; `None` when HEAD is detached (or unborn).
async fn head_branch(dir: &Path) -> Result<Option<String>, GitError> {
    let out = run_git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).await?;
    Ok(non_empty(&out.stdout).filter(|_| out.ok))
}

/// `ahead N`, `behind N` (or both) from `%(upstream:track)`, which is empty when the
/// branch and its upstream are even.
pub(super) fn parse_track(text: &str) -> (u32, u32) {
    let mut ahead = 0;
    let mut behind = 0;
    let inner = field(text)
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    for part in inner.split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

/// The local and remote-tracking branches of `dir`.
pub(super) async fn read_branches(dir: &Path) -> Result<Branches, GitError> {
    // A symbolic ref (`origin/HEAD`) is not a branch: it points at one.
    let out = run_git(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(upstream:short)%00%(upstream:track)%00%(HEAD)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ],
    )
    .await?;
    if !out.ok {
        return Err(GitError::Failed(format!(
            "git for-each-ref failed: {}",
            out.stderr
        )));
    }
    let mut entries = Vec::new();
    for line in out.stdout.lines() {
        let fields: Vec<&str> = line.split('\0').collect();
        if fields.len() < 6 || !field(fields[5]).trim().is_empty() {
            continue;
        }
        let full = field(fields[0]);
        let (name, remote) = if let Some(name) = full.strip_prefix("refs/heads/") {
            (name, false)
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            (name, true)
        } else {
            continue;
        };
        let Some(sha) = non_empty(fields[1]) else {
            continue;
        };
        let (ahead, behind) = parse_track(fields[3]);
        entries.push(Branch {
            name: name.to_owned(),
            remote,
            sha,
            upstream: non_empty(fields[2]),
            ahead,
            behind,
            current: field(fields[4]).trim() == "*",
        });
    }
    Ok(Branches {
        root: dir.to_path_buf(),
        entries,
        head: head_branch(dir).await?,
        head_sha: head_commit(dir).await?,
    })
}

/// The state one porcelain-v2 column means.
fn state_of(byte: u8) -> FileState {
    match byte {
        b'.' => FileState::Unchanged,
        b'M' => FileState::Modified,
        b'A' => FileState::Added,
        b'D' => FileState::Deleted,
        b'R' => FileState::Renamed,
        b'C' => FileState::Copied,
        b'T' => FileState::TypeChanged,
        b'U' => FileState::Unmerged,
        _ => FileState::Unknown,
    }
}

/// The two states of a record's `XY` field.
fn parse_xy(xy: &str) -> (FileState, FileState) {
    let bytes = xy.as_bytes();
    (
        state_of(bytes.first().copied().unwrap_or(b'.')),
        state_of(bytes.get(1).copied().unwrap_or(b'.')),
    )
}

/// `# branch.*` headers of a porcelain-v2 status.
fn parse_header(header: &str, status: &mut Status) {
    let Some((name, value)) = header.split_once(' ') else {
        return;
    };
    let value = value.trim();
    match name {
        "branch.oid" if value != "(initial)" => status.head = Some(value.to_owned()),
        "branch.head" if value != "(detached)" => status.branch = Some(value.to_owned()),
        "branch.upstream" => status.upstream = Some(value.to_owned()),
        "branch.ab" => {
            for part in value.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    status.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    status.behind = n.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

/// Parses `git status --porcelain=v2 -z --branch --untracked-files=all`.
pub(super) fn parse_status(output: &str) -> Status {
    let mut status = Status::default();
    let records: Vec<&str> = output.split('\0').collect();
    let mut i = 0;
    while i < records.len() {
        let record = field(records[i]);
        i += 1;
        let Some(kind) = record.as_bytes().first().copied() else {
            continue;
        };
        match kind {
            b'#' => parse_header(record.trim_start_matches("# "), &mut status),
            // `1 XY sub mH mI mW hH hI path`
            b'1' => {
                let fields: Vec<&str> = record.splitn(9, ' ').collect();
                if fields.len() == 9 {
                    let (index, worktree) = parse_xy(fields[1]);
                    status.entries.push(StatusEntry {
                        path: fields[8].to_owned(),
                        orig_path: None,
                        index,
                        worktree,
                        untracked: false,
                        conflicted: false,
                    });
                }
            }
            // `2 XY sub mH mI mW hH hI Xscore path`, then the old path as its own record.
            b'2' => {
                let fields: Vec<&str> = record.splitn(10, ' ').collect();
                let orig_path = records.get(i).and_then(|old| non_empty(old));
                i += 1;
                if fields.len() == 10 {
                    let (index, worktree) = parse_xy(fields[1]);
                    status.entries.push(StatusEntry {
                        path: fields[9].to_owned(),
                        orig_path,
                        index,
                        worktree,
                        untracked: false,
                        conflicted: false,
                    });
                }
            }
            // `u XY sub m1 m2 m3 mW h1 h2 h3 path`
            b'u' => {
                let fields: Vec<&str> = record.splitn(11, ' ').collect();
                if fields.len() == 11 {
                    let (index, worktree) = parse_xy(fields[1]);
                    status.entries.push(StatusEntry {
                        path: fields[10].to_owned(),
                        orig_path: None,
                        index,
                        worktree,
                        untracked: false,
                        conflicted: true,
                    });
                }
            }
            // `? path`: untracked. An ignored `!` record is not a change: it is skipped.
            b'?' => {
                let Some(path) = record.get(2..).filter(|path| !path.is_empty()) else {
                    continue;
                };
                status.entries.push(StatusEntry {
                    path: path.to_owned(),
                    orig_path: None,
                    index: FileState::Unchanged,
                    worktree: FileState::Unchanged,
                    untracked: true,
                    conflicted: false,
                });
            }
            _ => {}
        }
    }
    status
}

/// The working copy status of `dir`.
pub(super) async fn read_status(dir: &Path) -> Result<Status, GitError> {
    let out = run_git(
        dir,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ],
    )
    .await?;
    if !out.ok {
        return Err(GitError::Failed(format!(
            "git status failed: {}",
            out.stderr
        )));
    }
    Ok(Status {
        root: dir.to_path_buf(),
        ..parse_status(&out.stdout)
    })
}

/// What one commit says about itself: the NUL-separated fields, then the whole message.
const COMMIT_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%aI%x00%s%x00%B";

/// One commit's details.
pub(super) async fn read_commit(dir: &Path, sha: &str) -> Result<CommitDetail, GitError> {
    if !valid_sha(sha) {
        return Err(GitError::BadRequest(format!(
            "{sha:?} is not a commit sha (4 to 40 lowercase hex digits)"
        )));
    }
    let spec = format!("{sha}^{{commit}}");
    let found = run_git(dir, &["rev-parse", "--verify", "-q", &spec]).await?;
    let Some(full) = non_empty(&found.stdout).filter(|_| found.ok) else {
        return Err(GitError::NotFound(format!("no commit {sha}")));
    };
    let out = run_git(dir, &["show", "-s", COMMIT_FORMAT, &full]).await?;
    if !out.ok {
        return Err(GitError::NotFound(format!("no commit {sha}")));
    }
    let fields: Vec<&str> = out.stdout.split('\0').collect();
    if fields.len() < 7 {
        return Err(GitError::Failed(format!("git show {full} printed nothing")));
    }
    Ok(CommitDetail {
        root: dir.to_path_buf(),
        sha: field(fields[0]).to_owned(),
        parents: field(fields[1])
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        author: field(fields[2]).to_owned(),
        author_email: field(fields[3]).to_owned(),
        time: DateTime::parse_from_rfc3339(field(fields[4]))
            .map(|time| time.with_timezone(&Utc))
            .unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        subject: field(fields[5]).to_owned(),
        message: field(fields[6].trim_end_matches(['\n', '\r'])).to_owned(),
    })
}

/// Every ref of `dir`: HEAD, local and remote-tracking branches, and tags. An annotated
/// tag names the commit it is on, not its own tag object.
async fn repo_refs(dir: &Path) -> Result<Vec<RepoRef>, GitError> {
    let out = run_git(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(*objectname)%00%(symref)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )
    .await?;
    if !out.ok {
        return Err(GitError::Failed(format!(
            "git for-each-ref failed: {}",
            out.stderr
        )));
    }
    let mut refs = Vec::new();
    if let Some(sha) = head_commit(dir).await? {
        refs.push(RepoRef {
            name: "HEAD".to_owned(),
            kind: RepoRefKind::Head,
            sha,
        });
    }
    for line in out.stdout.lines() {
        let fields: Vec<&str> = line.split('\0').collect();
        if fields.len() < 4 || !field(fields[3]).trim().is_empty() {
            continue;
        }
        let full = field(fields[0]);
        let (name, kind) = if let Some(name) = full.strip_prefix("refs/heads/") {
            (name, RepoRefKind::Local)
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            (name, RepoRefKind::Remote)
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            (name, RepoRefKind::Tag)
        } else {
            continue;
        };
        // An annotated tag's own object is not a commit; its peeled target is.
        let sha = non_empty(fields[2]).or_else(|| non_empty(fields[1]));
        let Some(sha) = sha else {
            continue;
        };
        refs.push(RepoRef {
            name: name.to_owned(),
            kind,
            sha,
        });
    }
    Ok(refs)
}

/// The whole repository's graph: `git log --all`, cut to `limit` (200 when none was asked,
/// at most 500), each commit naming the refs that point at it.
pub(super) async fn read_graph(dir: &Path, limit: usize) -> Result<RepoGraph, GitError> {
    let limit = if limit == 0 {
        GRAPH_LIMIT
    } else {
        limit.min(GRAPH_MAX)
    };
    let refs = repo_refs(dir).await?;
    let (mut commits, truncated) = crate::graph::log(dir, &["--all".to_owned()], limit).await?;
    for commit in &mut commits {
        commit.refs = refs
            .iter()
            .filter(|entry| entry.sha == commit.sha)
            .map(|entry| entry.name.clone())
            .collect();
    }
    Ok(RepoGraph {
        root: dir.to_path_buf(),
        refs,
        commits,
        truncated,
    })
}
