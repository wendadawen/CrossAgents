use std::path::{Path, PathBuf};

use crossagents_core::{Agent, RunId, TaskId};

use crate::engine::Orchestrator;

use super::repo::rel_at;
use super::{
    ChangeEntry, FileError, FileView, Kind, RESOLVE_LIMIT, Resolved, Search, Tree,
    canonical_dir_async, changes, list_dir, list_dir_at, read_file_async, read_file_at,
    resolve_in_root, resolve_in_root_async, search,
};

/// What `abs` is now; `None` when it is gone.
fn kind_of(abs: &Path) -> Option<Kind> {
    let meta = std::fs::metadata(abs).ok()?;
    Some(if meta.is_dir() { Kind::Dir } else { Kind::File })
}

/// `dir`, or `fallback` when `dir` is gone and `fallback` names somewhere (an empty one does
/// not: then the error names `dir`).
fn present_or(dir: PathBuf, fallback: &Path) -> PathBuf {
    if dir.is_dir() || fallback.as_os_str().is_empty() {
        dir
    } else {
        fallback.to_path_buf()
    }
}

/// What an agent's files are: where it works now, or its home once that is gone (the worktree
/// of a task that ended and was removed, before the agent moved back).
#[cfg(test)]
pub(super) fn agent_files_dir(agent: &Agent) -> PathBuf {
    present_or(agent.cwd.clone(), &agent.home)
}

/// What a run's files are: its integration checkout, or the repository once that is gone (a
/// round that landed: the hub removed the checkout, and what it merged is in the repository).
#[cfg(test)]
pub(super) fn run_files_dir(integration: PathBuf, repo: &Path) -> PathBuf {
    present_or(integration, repo)
}

/// Whose files a request reads.
#[derive(Debug, Clone, Copy)]
pub enum FilesScope<'a> {
    /// A session's workspace (`agent.cwd`).
    Agent(&'a Agent),
    /// A run's integration checkout.
    Run(RunId),
    /// A task's worktree.
    Task { run: RunId, task: TaskId },
}

impl Orchestrator {
    /// The directory whose files `scope` offers, as the file system names it. A task
    /// without a worktree (not started, or ended) has nothing to read. A run whose
    /// integration checkout is gone (it landed) offers its repository, an agent whose
    /// workspace is gone its home.
    pub async fn files_root(&self, scope: FilesScope<'_>) -> Result<PathBuf, FileError> {
        enum Candidate {
            Direct(PathBuf),
            Pair(PathBuf, PathBuf),
        }
        let candidate = match scope {
            FilesScope::Agent(agent) => Candidate::Pair(agent.cwd.clone(), agent.home.clone()),
            FilesScope::Run(run) => {
                let run = self.store.get_run(run).await?;
                Candidate::Pair(self.integration_path(&run), run.repo)
            }
            FilesScope::Task { run, task } => {
                let task = self.store.get_task(task).await?;
                if task.run_id != run {
                    return Err(FileError::NotFound(format!("no task {}", task.key)));
                }
                Candidate::Direct(task.worktree.clone().ok_or_else(|| {
                    FileError::NotFound(format!(
                        "#{} has no worktree (not started, or ended)",
                        task.key
                    ))
                })?)
            }
        };
        match candidate {
            Candidate::Direct(dir) => canonical_dir_async(dir).await,
            Candidate::Pair(primary, fallback) => {
                tokio::task::spawn_blocking(move || {
                    super::canonical_dir(&present_or(primary, &fallback))
                })
                .await
                .map_err(|e| FileError::Failed(format!("cannot resolve workspace: {e}")))?
            }
        }
    }

    /// One directory of `scope`, from the working copy or from `git_ref`.
    pub async fn files_tree(
        &self,
        scope: FilesScope<'_>,
        path: &str,
        git_ref: Option<&str>,
        all: bool,
    ) -> Result<Tree, FileError> {
        let root = self.files_root(scope).await?;
        match git_ref {
            None => {
                let (dir, rel) = resolve_in_root_async(root.clone(), path.to_owned()).await?;
                let entries = list_dir(&dir, &rel, all).await?;
                Ok(Tree {
                    root,
                    path: rel,
                    entries,
                })
            }
            Some(git_ref) => {
                let rel = rel_at(&root, path)?;
                let entries = list_dir_at(&root, git_ref, &rel).await?;
                Ok(Tree {
                    root,
                    path: rel,
                    entries,
                })
            }
        }
    }

    /// One file of `scope`, from the working copy or from `git_ref`.
    pub async fn files_content(
        &self,
        scope: FilesScope<'_>,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<FileView, FileError> {
        let root = self.files_root(scope).await?;
        match git_ref {
            None => {
                let (abs_path, path) = resolve_in_root_async(root.clone(), path.to_owned()).await?;
                let contents = read_file_async(abs_path.clone(), path.clone()).await?;
                Ok(FileView {
                    root,
                    path,
                    abs_path,
                    contents,
                })
            }
            Some(git_ref) => {
                let path = rel_at(&root, path)?;
                let contents = read_file_at(&root, git_ref, &path).await?;
                let abs_path = if path.is_empty() {
                    root.clone()
                } else {
                    root.join(&path)
                };
                Ok(FileView {
                    root,
                    path,
                    abs_path,
                    contents,
                })
            }
        }
    }

    /// The workspace's uncommitted changes; `None` outside a git repository.
    pub async fn files_status(
        &self,
        scope: FilesScope<'_>,
    ) -> Result<(PathBuf, Option<Vec<ChangeEntry>>), FileError> {
        let root = self.files_root(scope).await?;
        let changes = changes(&root).await?;
        Ok((root, changes))
    }

    /// Files across the whole workspace whose path contains `query`.
    pub async fn files_search(
        &self,
        scope: FilesScope<'_>,
        query: &str,
        all: bool,
    ) -> Result<(PathBuf, Search), FileError> {
        let root = self.files_root(scope).await?;
        let found = search(&root, query, all).await?;
        Ok((root, found))
    }

    /// Which of `inputs` name something inside `scope`, in their order; `None` for a path
    /// that is missing or outside, rather than an error.
    pub async fn files_resolve(
        &self,
        scope: FilesScope<'_>,
        inputs: &[String],
    ) -> Result<Vec<Option<Resolved>>, FileError> {
        if inputs.len() > RESOLVE_LIMIT {
            return Err(FileError::BadRequest(format!(
                "at most {RESOLVE_LIMIT} paths at a time"
            )));
        }
        let root = self.files_root(scope).await?;
        let inputs: Vec<String> = inputs.to_vec();
        tokio::task::spawn_blocking(move || {
            inputs
                .iter()
                .map(|input| match resolve_in_root(&root, input) {
                    Ok((abs_path, path)) => kind_of(&abs_path).map(|kind| Resolved {
                        path,
                        abs_path,
                        kind,
                    }),
                    Err(_) => None,
                })
                .collect()
        })
        .await
        .map_err(|e| FileError::Failed(format!("cannot resolve paths: {e}")))
    }
}
