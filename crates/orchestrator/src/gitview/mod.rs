//! The read-only Git view of a project: its local and remote branches,
//! the working copy's status, one commit's details, and the repository's whole graph.
//!
//! Every command only reads (`for-each-ref`, `rev-parse`, `status`, `log`, `show`); nothing
//! fetches, switches a branch or moves HEAD. Only directories the hub knows — where an agent
//! works, and the repository of a run — are read: a path that leads anywhere else, through
//! `..`, a symlink or an absolute path, is refused before git sees it.


mod read;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use crossagents_core::CoreError;

use crate::engine::Orchestrator;
use crate::files::rel_of;
use crate::graph::{CommitNode, commit_diff, validate_sha};
use crate::review::Changes;

use read::{is_absolute, is_repo, read_branches, read_commit, read_graph, read_status};

/// Why a Git view request was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// The path does not name a project the hub knows.
    Outside(String),
    /// Nothing of that name is there: a missing directory, or a commit no ref reaches.
    NotFound(String),
    /// A known project directory is not in a git repository.
    Conflict(String),
    /// An invalid request.
    BadRequest(String),
    /// The file system or git failed.
    Failed(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outside(what) => write!(f, "not a project the hub knows: {what}"),
            Self::NotFound(what) => write!(f, "not found: {what}"),
            Self::Conflict(what) => write!(f, "{what}"),
            Self::BadRequest(what) => write!(f, "{what}"),
            Self::Failed(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for GitError {}

impl From<CoreError> for GitError {
    fn from(err: CoreError) -> Self {
        match err {
            err @ CoreError::NotFound { .. } => Self::NotFound(err.to_string()),
            err => Self::Failed(err.to_string()),
        }
    }
}

/// One branch of a project: a local one (`refs/heads/…`) or a remote-tracking one
/// (`refs/remotes/…`), with what it tracks and how far it has drifted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// The short name: `main`, `origin/main`.
    pub name: String,
    /// A remote-tracking branch rather than a local one.
    pub remote: bool,
    pub sha: String,
    /// The branch it tracks, by short name (`origin/main`).
    pub upstream: Option<String>,
    /// Commits the branch has that its upstream does not.
    pub ahead: u32,
    /// Commits the upstream has that the branch does not.
    pub behind: u32,
    /// HEAD points at this branch.
    pub current: bool,
}

/// A project's branches, local and remote, and where HEAD is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branches {
    /// The project directory, canonical.
    pub root: PathBuf,
    pub entries: Vec<Branch>,
    /// The branch HEAD is on; `None` when HEAD is detached.
    pub head: Option<String>,
    /// The commit HEAD names; `None` in a repository without commits.
    pub head_sha: Option<String>,
}

/// One side of a file's state, as `git status --porcelain=v2` writes it: the index (`X`)
/// or the working tree (`Y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Unchanged,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Unknown,
}

/// One changed path of the working copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Relative to the project root, with `/`.
    pub path: String,
    /// The path before a rename or copy.
    pub orig_path: Option<String>,
    pub index: FileState,
    pub worktree: FileState,
    /// Git does not track the file (a `?` record).
    pub untracked: bool,
    /// An unresolved merge (a `u` record).
    pub conflicted: bool,
}

/// A project's working copy status, including what its branch tracks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The project directory, canonical.
    pub root: PathBuf,
    /// The commit HEAD is at; `None` in a repository without commits.
    pub head: Option<String>,
    /// The branch HEAD is on; `None` when HEAD is detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<StatusEntry>,
}

/// One commit, with the whole message and its parents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    /// The project directory, canonical.
    pub root: PathBuf,
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub time: DateTime<Utc>,
    pub subject: String,
    /// The whole message, subject line and body.
    pub message: String,
}

/// What a ref of the whole-repository graph is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoRefKind {
    Head,
    Local,
    Remote,
    Tag,
}

/// A ref shown in the whole-repository graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub name: String,
    pub kind: RepoRefKind,
    pub sha: String,
}

/// A repository's commits (`git log --all`), newest first, and the refs they belong to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoGraph {
    /// The project directory, canonical.
    pub root: PathBuf,
    pub refs: Vec<RepoRef>,
    pub commits: Vec<CommitNode>,
    /// There were more commits than the limit and they were cut.
    pub truncated: bool,
}

impl Orchestrator {
    /// The project directories the Git view may read: where every agent works, and every
    /// run's repository, as the file system names them. A directory that is gone is skipped.
    pub async fn git_roots(&self) -> Result<Vec<PathBuf>, CoreError> {
        let agents = self.store.list_agents().await?;
        let runs = self.store.list_runs().await?;
        tokio::task::spawn_blocking(move || {
            let mut roots: Vec<PathBuf> = Vec::new();
            for agent in agents {
                push_dir(&mut roots, &agent.cwd);
            }
            for run in runs {
                push_dir(&mut roots, &run.repo);
            }
            roots
        })
        .await
        .map_err(|e| CoreError::Storage(format!("cannot list git roots: {e}")))
    }

    /// The project directory `input` names, when the hub knows it.
    ///
    /// `input` must be an absolute path naming where an agent works or a run's repository.
    /// A path with a `..` segment, a relative path, a symlink that leaves the project, or
    /// any absolute path outside those directories is [`GitError::Outside`]; one that is
    /// not there is [`GitError::NotFound`].
    async fn git_root(&self, input: &str) -> Result<PathBuf, GitError> {
        let path = input.replace('\\', "/");
        if path.trim().is_empty() {
            return Err(GitError::BadRequest("give the path of a project".into()));
        }
        if path.contains('\0') {
            return Err(GitError::BadRequest("the path contains a NUL byte".into()));
        }
        if path.split('/').any(|part| part == "..") {
            return Err(GitError::Outside(format!("{input:?} has a `..` segment")));
        }
        if !is_absolute(&path) {
            return Err(GitError::Outside(format!(
                "{input:?} is not an absolute path"
            )));
        }
        let path_owned = path.clone();
        let input_err = input.to_owned();
        let abs = tokio::task::spawn_blocking(move || {
            let abs = dunce::canonicalize(&path_owned)
                .map_err(|_| GitError::NotFound(format!("no project at {input_err}")))?;
            if !abs.is_dir() {
                return Err(GitError::NotFound(format!("no project at {input_err}")));
            }
            Ok(abs)
        })
        .await
        .map_err(|e| GitError::Failed(format!("cannot resolve project path: {e}")))??;
        let roots = self.git_roots().await?;
        if roots
            .iter()
            .any(|root| rel_of(root, &abs).as_deref() == Some(""))
        {
            return Ok(abs);
        }
        Err(GitError::Outside(format!(
            "{input:?} is not a project the hub knows"
        )))
    }

    /// [`Self::git_root`], and then a check that git can read it.
    async fn git_repo(&self, input: &str) -> Result<PathBuf, GitError> {
        let root = self.git_root(input).await?;
        if !is_repo(&root).await? {
            return Err(GitError::Conflict(format!(
                "{} is not in a git repository",
                root.display()
            )));
        }
        Ok(root)
    }

    /// The local and remote-tracking branches of a project, with their upstreams.
    pub async fn git_branches(&self, path: &str) -> Result<Branches, GitError> {
        read_branches(&self.git_repo(path).await?).await
    }

    /// The working copy status of a project, `git status --porcelain=v2`.
    pub async fn git_status(&self, path: &str) -> Result<Status, GitError> {
        read_status(&self.git_repo(path).await?).await
    }

    /// One commit of a project: its author, time, whole message and parents.
    pub async fn git_commit(&self, path: &str, sha: &str) -> Result<CommitDetail, GitError> {
        validate_sha(sha).map_err(GitError::BadRequest)?;
        read_commit(&self.git_repo(path).await?, sha).await
    }

    /// What one commit of a known project changed, against its first parent.
    pub async fn git_commit_diff(&self, path: &str, sha: &str) -> Result<Changes, GitError> {
        validate_sha(sha).map_err(GitError::BadRequest)?;
        let root = self.git_repo(path).await?;
        Ok(commit_diff(&root, sha).await?)
    }

    /// The whole repository's graph (`--all`), at most `limit` commits.
    pub async fn git_graph(&self, path: &str, limit: usize) -> Result<RepoGraph, GitError> {
        read_graph(&self.git_repo(path).await?, limit).await
    }
}

/// Adds `path` to the known project directories, canonicalized; a path that is gone, is not
/// a directory, or is already there is skipped.
fn push_dir(roots: &mut Vec<PathBuf>, path: &Path) {
    let Ok(abs) = dunce::canonicalize(path) else {
        return;
    };
    if !abs.is_dir() {
        return;
    }
    if roots
        .iter()
        .any(|root| rel_of(root, &abs).as_deref() == Some(""))
    {
        return;
    }
    roots.push(abs);
}
