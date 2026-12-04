//! The execution checkout of one review attempt. A detached Git worktree can have local
//! edits and commits without changing the worker's branch or the integration branch.
use std::path::{Path, PathBuf};

use crossagents_core::{CoreError, Run, Task, TaskId};

pub(crate) struct ReviewWorkspace {
    pub(crate) path: PathBuf,
    pub(crate) sha: String,
}

impl ReviewWorkspace {
    pub(crate) fn new(run_dir: &Path, task: &Task, attempt: u32, sha: String) -> Self {
        Self {
            path: run_dir.join(format!(".review-{}-{attempt}", task.id)),
            sha,
        }
    }

    pub(crate) fn issued(run_dir: &Path, run: &Run, task: &Task) -> Result<Self, CoreError> {
        let review = Self::new(
            run_dir,
            task,
            task.report.review_attempt,
            task.report.reviewed_sha.clone().unwrap_or_default(),
        );
        if !run.versioned()
            || task.run_id != run.id
            || task.report.review_attempt == 0
            || review.sha.is_empty()
            || task.report.review_workspace.as_ref() != Some(&review.path)
        {
            return Err(CoreError::Conflict(
                "review has no matching isolated checkout".into(),
            ));
        }
        Ok(review)
    }

    pub(crate) fn is_review_path(path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            return false;
        };
        let Some((task, attempt)) = name
            .strip_prefix(".review-")
            .and_then(|s| s.rsplit_once('-'))
        else {
            return false;
        };
        task.parse::<TaskId>().is_ok() && attempt.parse::<u32>().is_ok_and(|n| n > 0)
    }
}
