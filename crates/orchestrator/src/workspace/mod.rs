//! Where tasks run and how their results are merged: git worktrees, or,
//! for a directory outside version control, the directory itself.

mod git;
mod review;
mod targets;
#[cfg(test)]
mod tests;

use std::path::Path;

use async_trait::async_trait;
use crossagents_core::{CoreError, LandMode};

pub(crate) use git::GitWorkspaces;
#[cfg(test)]
pub(crate) use git::without_ai_attribution;
pub(crate) use git::{NEVER_ADDED, author_args};
pub(crate) use review::ReviewWorkspace;
pub use targets::worktree_env;
pub(crate) use targets::{
    SHARED_TARGETS, build_cache_size, process_env, prune_all_targets, prune_run_targets,
    remove_run_build_dirs, remove_run_targets_except, remove_target, worktree_path,
    worktree_run_env,
};
#[cfg(test)]
pub(crate) use targets::{target_dir, worktree_dirs};

/// Isolated working copies for a run and its tasks.
#[async_trait]
pub(crate) trait WorkspaceProvider: Send + Sync {
    /// Whether `dir` is in a git repository with at least one commit. Runs elsewhere
    /// work in place.
    async fn versioned(&self, dir: &Path) -> bool;
    /// The branch `repo` currently has checked out.
    async fn current_branch(&self, repo: &Path) -> Result<String, CoreError>;
    /// Create and check out a branch in an existing checkout.
    async fn create_branch(&self, path: &Path, branch: &str, base: &str) -> Result<(), CoreError> {
        let _ = (path, branch, base);
        Err(CoreError::Conflict(
            "branch creation is unsupported by this workspace provider".into(),
        ))
    }
    /// Creates `branch` from `base` in a new working copy at `path`.
    async fn create(
        &self,
        repo: &Path,
        branch: &str,
        base: &str,
        path: &Path,
    ) -> Result<(), CoreError>;
    /// Open a disposable detached checkout at the precise review commit.
    async fn create_review(
        &self,
        _repo: &Path,
        _review: &ReviewWorkspace,
    ) -> Result<(), CoreError> {
        Err(CoreError::Unsupported("isolated review workspace".into()))
    }
    /// Confirm the same checkout still descends from its issued commit.
    async fn validate_review(
        &self,
        _repo: &Path,
        _review: &ReviewWorkspace,
    ) -> Result<(), CoreError> {
        Err(CoreError::Unsupported("isolated review workspace".into()))
    }
    /// Commits everything in `path`. Returns `false` if there was nothing to commit.
    async fn commit_all(&self, path: &Path, message: &str) -> Result<bool, CoreError>;
    /// Summary of what `path` changed relative to `base`.
    async fn diff_stat(&self, path: &Path, base: &str) -> Result<String, CoreError>;
    /// What `path` changed relative to `base`, committed or not (new files included),
    /// limited to `paths` when given. A unified diff.
    async fn diff(&self, path: &Path, base: &str, paths: &[String]) -> Result<String, CoreError>;
    /// What `branch` adds on top of `base` in `repo` (`git diff base...branch`): what landing
    /// it would bring into `base`.
    async fn branch_diff(&self, repo: &Path, base: &str, branch: &str)
    -> Result<String, CoreError>;
    /// Merges `branch` into the branch checked out at `into`. On conflict the merge is
    /// aborted and the error describes it: the conflicting files and their conflict hunks.
    async fn merge(&self, into: &Path, branch: &str, message: &str) -> Result<(), CoreError>;
    /// Whether the exact commit is reachable from the named integration branch.
    async fn contains_commit(
        &self,
        _repo: &Path,
        _branch: &str,
        _sha: &str,
    ) -> Result<bool, CoreError> {
        Ok(false)
    }
    /// Brings `branch` into `base` in `repo` (merge or squash), or opens a pull request.
    /// Merging in a checkout of `base` leaves what is not committed there as it is, and
    /// refuses when it is staged or in a file the branch changes too. Returns the commit or the
    /// pull request's URL.
    async fn land(
        &self,
        repo: &Path,
        base: &str,
        branch: &str,
        mode: LandMode,
        message: &str,
    ) -> Result<String, CoreError>;
    /// A working copy of the existing `branch` at `path`.
    async fn checkout(&self, repo: &Path, branch: &str, path: &Path) -> Result<(), CoreError>;
    /// [`Self::land`], in a directory another run's lead is working in (`held`): refused
    /// before anything is written there, so that a merge never starts in a working copy
    /// someone else is changing. This is the check
    /// `check_checkout` makes for the person's own uncommitted work, taken first: the
    /// person's directory is held by the hub, which a working copy's git state cannot say.
    async fn land_held(
        &self,
        repo: &Path,
        base: &str,
        branch: &str,
        mode: LandMode,
        message: &str,
        held: Option<&crossagents_core::Run>,
    ) -> Result<String, CoreError> {
        if let Some(holder) = held {
            return Err(CoreError::Conflict(crate::dirlock::busy(holder, repo)));
        }
        self.land(repo, base, branch, mode, message).await
    }
    /// Merges what `base` gained into the branch checked out at `into`, before landing. On conflict nothing changes and the conflicts are told.
    async fn sync_base(&self, into: &Path, base: &str) -> Result<Synced, CoreError>;
    /// Removes the working copy at `path`; with `delete_branch`, also `branch`.
    async fn remove(&self, repo: &Path, path: &Path, branch: Option<&str>)
    -> Result<(), CoreError>;
    /// Deletes `branch` in `repo`, whether or not a working copy has it (a merged task's
    /// branch outlives its worktree). A branch that is already gone is not an error.
    async fn delete_branch(&self, repo: &Path, branch: &str) -> Result<(), CoreError>;
    /// Whether `branch` exists in `repo`.
    async fn has_branch(&self, repo: &Path, branch: &str) -> bool {
        let _ = (repo, branch);
        false
    }
    /// The files `path` changed and did not commit: edits and untracked files, by path.
    async fn uncommitted(&self, path: &Path) -> Result<Vec<String>, CoreError>;
    /// The files `path` changed relative to `base`, committed or not, untracked included.
    async fn changed_files(&self, path: &Path, base: &str) -> Result<Vec<String>, CoreError> {
        let _ = (path, base);
        Ok(Vec::new())
    }
    /// Resolve a historical landing reference to its full commit identity.
    async fn resolve_commit(&self, _repo: &Path, _reference: &str) -> Result<String, CoreError> {
        Err(CoreError::Conflict("commit identity unavailable".into()))
    }

    /// Full commit identity of the named branch, independent of any checked-out branch.
    async fn branch_head(&self, _repo: &Path, _branch: &str) -> Result<String, CoreError> {
        Err(CoreError::Conflict("branch identity unavailable".into()))
    }
    /// The commit checked out at `path`; empty where there are no commits.
    async fn head(&self, path: &Path) -> Result<String, CoreError> {
        let _ = path;
        Ok(String::new())
    }
    /// Forgets working copies of `repo` whose directory is gone (deleted by hand when
    /// removing them failed), so their branches can be checked out again.
    async fn prune(&self, repo: &Path) -> Result<(), CoreError> {
        let _ = repo;
        Ok(())
    }
}

/// What bringing the base branch into a run branch did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Synced {
    /// The base gained nothing the branch lacks.
    UpToDate,
    /// Merged in cleanly (a merge commit on the branch).
    Merged,
    /// It conflicts; the merge was undone. The conflicting files and their hunks.
    Conflicts { files: Vec<String>, detail: String },
}

/// [`WorkspaceProvider`] for a directory outside version control: every task works in the
/// directory itself, so there is nothing to create, commit, merge, land or remove.
#[derive(Debug, Clone, Default)]
pub(crate) struct InPlaceWorkspaces;

const NOT_VERSIONED: &str =
    "this directory is not under version control, so there is no diff; read the files instead";

#[async_trait]
impl WorkspaceProvider for InPlaceWorkspaces {
    async fn versioned(&self, _: &Path) -> bool {
        false
    }

    async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
        Ok(String::new())
    }

    async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
        Ok(())
    }

    async fn commit_all(&self, _: &Path, _: &str) -> Result<bool, CoreError> {
        Ok(false)
    }

    async fn diff_stat(&self, _: &Path, _: &str) -> Result<String, CoreError> {
        Err(CoreError::Conflict(NOT_VERSIONED.into()))
    }

    async fn diff(&self, _: &Path, _: &str, _: &[String]) -> Result<String, CoreError> {
        Err(CoreError::Conflict(NOT_VERSIONED.into()))
    }

    async fn branch_diff(&self, _: &Path, _: &str, _: &str) -> Result<String, CoreError> {
        Err(CoreError::Conflict(NOT_VERSIONED.into()))
    }

    async fn merge(&self, _: &Path, _: &str, _: &str) -> Result<(), CoreError> {
        Ok(())
    }

    async fn land(
        &self,
        repo: &Path,
        _: &str,
        _: &str,
        _: LandMode,
        _: &str,
    ) -> Result<String, CoreError> {
        Ok(repo.display().to_string())
    }

    async fn checkout(&self, _: &Path, _: &str, _: &Path) -> Result<(), CoreError> {
        Ok(())
    }

    async fn sync_base(&self, _: &Path, _: &str) -> Result<Synced, CoreError> {
        Ok(Synced::UpToDate)
    }

    async fn remove(&self, _: &Path, _: &Path, _: Option<&str>) -> Result<(), CoreError> {
        Ok(())
    }

    async fn delete_branch(&self, _: &Path, _: &str) -> Result<(), CoreError> {
        Ok(())
    }

    async fn uncommitted(&self, _: &Path) -> Result<Vec<String>, CoreError> {
        Ok(Vec::new())
    }
}
