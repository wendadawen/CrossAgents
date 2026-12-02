//! Applying workers' results to the person's own directory.
//!
//! A run whose lead works in place gathers its workers on a hub-owned integration branch.
//! When its result is applied, the person's directory is one side of a three-way merge:
//!
//! * **base** — the last integration result already applied (the dispatch snapshot when
//!   nothing was), so what is written is exactly what the workers added since;
//! * **ours** — the directory's content *now*, uncommitted work and all, as a tree built in
//!   an index of its own;
//! * **theirs** — the integration branch's tree.
//!
//! `git merge-tree --write-tree` does the merge. A conflict writes **nothing**: the files and
//! what the workers did to them are returned, and the person decides. A clean merge is then
//! materialized file by file: all changed contents are written into a staging directory first
//! (`git checkout-index`, which applies `autocrlf`, `core.eol` and `.gitattributes` filters,
//! keeps binary content binary and executable bits executable), the directory is checked to
//! have stood still meanwhile, and only then are the files moved into place and deletions
//! performed. The person's index, branch, stash list and `HEAD` are never touched, and nothing
//! is committed.
//!
//! Applying is idempotent. A journal ([`State`]) records the result being applied and every
//! path's content before and after *before* the first byte is written, and the applied result
//! afterwards; an interrupted apply is resumed from it (paths already in their after state are
//! left, paths still in their before state are written, anything else is a conflict), and
//! applying the same integration result again writes nothing.

mod git;
#[cfg(test)]
mod tests;

use std::path::Path;

use chrono::{DateTime, Utc};
use crossagents_core::CoreError;
use serde::{Deserialize, Serialize};

use crate::verify::Verifier;
use git::{
    Merged, changed_between, current_tree, entries, merge_trees, ops_between, prefix_of,
    worker_diff, write_ops,
};

/// What applying one integration result did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(crate) enum Outcome {
    /// Written: `files` were added, changed or deleted in the directory. `own_changes` are
    /// the applied files the person had changed themselves since the base (the merge was not
    /// a plain fast-forward there), so checks run on the integration result did not see the
    /// content now in the directory; `checked_in_dir` is false then.
    Applied {
        result: String,
        files: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        own_changes: Vec<String>,
        checked_in_dir: bool,
        rerun: Option<ApplyRerun>,
    },
    /// This very result was applied before; nothing was written.
    AlreadyApplied { result: String },
    /// The directory already held the result (someone applied it, or the result changes
    /// nothing); recorded as applied.
    UpToDate {
        result: String,
        checked_in_dir: bool,
    },
    /// Nothing was written: the person's directory changed the same files.
    Conflict { files: Vec<String>, detail: String },
}

/// Checks re-run in the person's directory after applying worker changes on top of local edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplyRerun {
    pub results: Vec<crossagents_core::CheckResult>,
    pub error: Option<String>,
}

async fn rerun(dir: &Path, files: &[String], verifier: &dyn Verifier) -> Option<ApplyRerun> {
    if files.is_empty() {
        return None;
    }
    match crate::project::run_checks(dir) {
        Err(error) => Some(ApplyRerun {
            results: Vec::new(),
            error: Some(error),
        }),
        Ok(checks) => {
            let commands = checks.commands_for(files);
            let results = verifier.check_within(dir, &commands, checks.timeout).await;
            Some(ApplyRerun {
                results,
                error: None,
            })
        }
    }
}
#[cfg(test)]
impl Outcome {
    pub(crate) fn applied(&self) -> bool {
        matches!(self, Outcome::Applied { .. } | Outcome::UpToDate { .. })
    }
}

/// The journal: on disk next to the run's worktrees, so a hub that restarts still knows what
/// was applied and what was half-written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) applied: Option<Applied>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending: Option<Pending>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Applied {
    pub(crate) result: String,
    pub(crate) tree: String,
    pub(crate) at: DateTime<Utc>,
    #[serde(default)]
    pub(crate) files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub(crate) result: String,
    pub(crate) base: String,
    pub(crate) current: String,
    pub(crate) merged: String,
    pub(crate) at: DateTime<Utc>,
    pub(crate) files: Vec<String>,
    /// The applied files the person had changed themselves; kept for the resumed outcome.
    #[serde(default)]
    pub(crate) own_changes: Vec<String>,
}

impl State {
    pub(crate) async fn read_async(path: std::path::PathBuf) -> Result<Self, CoreError> {
        tokio::task::spawn_blocking(move || Self::read(&path))
            .await
            .map_err(|err| CoreError::Storage(format!("cannot join apply state read: {err}")))?
    }

    pub(crate) fn read(path: &Path) -> Result<Self, CoreError> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| {
                CoreError::Conflict(format!(
                    "cannot read the apply record {}: {err}; nothing was written",
                    path.display()
                ))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(CoreError::Storage(format!(
                "cannot read {}: {err}",
                path.display()
            ))),
        }
    }

    fn write(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| CoreError::Storage(err.to_string()))?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| CoreError::Storage(format!("cannot write the apply record: {err}")))?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, text)
            .map_err(|err| CoreError::Storage(format!("cannot write {}: {err}", temp.display())))?;
        // Rename is atomic where the target may be replaced; Windows refuses that, so an
        // existing record goes first (the window is a missing record, never a wrong one).
        if std::fs::rename(&temp, path).is_err() {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&temp, path).map_err(|err| {
                CoreError::Storage(format!("cannot write {}: {err}", path.display()))
            })?;
        }
        Ok(())
    }
}


/// One changed path between two trees.
#[derive(Debug, Clone)]
pub(super) struct Op {
    /// Repository-relative, as git names it.
    pub(super) path: String,
    /// Content before, `None` for a new file.
    pub(super) before: Option<String>,
    /// Content after, `None` for a deletion.
    pub(super) after: Option<String>,
    /// The mode the file must have after (`100644`, `100755`, `120000`).
    pub(super) mode: String,
    /// Whether only the mode changed (same content on both sides).
    pub(super) mode_only: bool,
}


/// Applies `result` (an integration commit) to `dir`, whose changes are the ones made on top
/// of `base` (the last applied result, or the dispatch snapshot). `state_path` is the journal.
#[cfg(test)]
pub(crate) async fn apply(
    dir: &Path,
    base: &str,
    result: &str,
    state_path: &Path,
) -> Result<Outcome, CoreError> {
    apply_with(
        dir,
        base,
        result,
        state_path,
        &crate::verify::ShellVerifier::default(),
    )
    .await
}

/// [`apply`] using a caller-supplied [`Verifier`] for post-apply check reruns.
pub(crate) async fn apply_with(
    dir: &Path,
    base: &str,
    result: &str,
    state_path: &Path,
    verifier: &dyn Verifier,
) -> Result<Outcome, CoreError> {
    let mut state = State::read(state_path)?;
    if let Some(applied) = &state.applied
        && applied.result == result
    {
        return Ok(Outcome::AlreadyApplied {
            result: result.to_owned(),
        });
    }
    // An earlier attempt was interrupted. Finish it first: the same result is resumed, and
    // an older one has to land before a later one can be described against it.
    if let Some(pending) = state.pending.clone() {
        let resumed = resume(dir, state_path, &mut state, verifier).await?;
        if pending.result == result {
            return Ok(resumed);
        }
        if let Outcome::Conflict { files, detail } = resumed {
            return Ok(Outcome::Conflict { files, detail });
        }
        state = State::read(state_path)?;
        if state.applied.as_ref().is_some_and(|a| a.result == result) {
            return Ok(Outcome::AlreadyApplied {
                result: result.to_owned(),
            });
        }
    }
    // What was applied last is the base of the new delta, whatever the caller read before an
    // interrupted apply was finished.
    let base = state
        .applied
        .as_ref()
        .map(|a| a.result.clone())
        .unwrap_or_else(|| base.to_owned());
    let base = base.as_str();

    let prefix = prefix_of(dir).await?;
    // What the directory held when the merge was about to be computed. Before a byte is
    // written it is read once more; if it moved, nothing is written and the paths that moved
    // are named.
    let fingerprint = crate::inplace::snapshot(dir).await?;
    let current = current_tree(dir).await?;
    let merged = match merge_trees(dir, base, &current, result).await? {
        Merged::Tree(tree) => tree,
        Merged::Conflicts(files) => {
            let detail = worker_diff(dir, base, result, &files).await;
            return Ok(Outcome::Conflict { files, detail });
        }
    };
    let ops = ops_between(dir, &prefix, &current, &merged).await?;
    if ops.is_empty() {
        record_applied(&mut state, state_path, result, &merged, Vec::new())?;
        return Ok(Outcome::UpToDate {
            result: result.to_owned(),
            checked_in_dir: true,
        });
    }
    // Which applied files the person had changed themselves: base against the directory.
    // The integration checks saw the worker's side only; on these the merged content is not
    // what they ran on.
    let base_entries = entries(dir, base).await?;
    let ours_entries = entries(dir, &current).await?;
    let own_changes: Vec<String> = ops
        .iter()
        .filter(|op| {
            base_entries.get(&op.path).map(|entry| &entry.oid)
                != ours_entries.get(&op.path).map(|entry| &entry.oid)
        })
        .map(|op| op.path.clone())
        .collect();
    // The directory was read a moment ago; if it moved since (an editor, a build), what was
    // merged is about other content: stop before writing anything.
    let now = crate::inplace::snapshot(dir).await?;
    if now != fingerprint {
        let latest = current_tree(dir).await?;
        let files = changed_between(dir, &current, &latest).await?;
        let detail = if files.is_empty() {
            // The content a tree sees did not move; the index or the branch did.
            format!(
                "{} changed (its staging area or branch moved) while the result was being \
                 prepared; nothing was written. Apply again when the directory stands still.",
                dir.display()
            )
        } else {
            format!(
                "{} changed while the result was being prepared; nothing was written. Changed \
                 since: {}",
                dir.display(),
                files.join(", ")
            )
        };
        return Ok(Outcome::Conflict { detail, files });
    }
    let files: Vec<String> = ops.iter().map(|op| op.path.clone()).collect();
    let pending = Pending {
        result: result.to_owned(),
        base: base.to_owned(),
        current,
        merged: merged.clone(),
        at: Utc::now(),
        files: files.clone(),
        own_changes: own_changes.clone(),
    };
    state.pending = Some(pending.clone());
    state.write(state_path)?;
    write_ops(dir, &prefix, &merged, &ops).await?;
    if let Some(bad) = verify(dir, &pending).await? {
        return Ok(Outcome::Conflict {
            files: bad,
            detail: format!(
                "the result was written but {} changed again at the same time; the apply is \
                 kept as unfinished — apply again to finish it",
                dir.display()
            ),
        });
    }
    record_applied(&mut state, state_path, result, &merged, files.clone())?;
    let rerun = rerun(dir, &own_changes, verifier).await;
    Ok(Outcome::Applied {
        rerun,
        result: result.to_owned(),
        files,
        checked_in_dir: own_changes.is_empty(),
        own_changes,
    })
}

/// Finishes an interrupted apply recorded in `state`.
async fn resume(
    dir: &Path,
    state_path: &Path,
    state: &mut State,
    verifier: &dyn Verifier,
) -> Result<Outcome, CoreError> {
    let Some(pending) = state.pending.clone() else {
        return Ok(Outcome::AlreadyApplied {
            result: state
                .applied
                .as_ref()
                .map(|a| a.result.clone())
                .unwrap_or_default(),
        });
    };
    let prefix = prefix_of(dir).await?;
    let now = current_tree(dir).await?;
    let ops = ops_between(dir, &prefix, &pending.current, &pending.merged).await?;
    let now_entries = entries(dir, &now).await?;
    let mut remaining = Vec::new();
    let mut clashes = Vec::new();
    for op in &ops {
        match now_entries.get(&op.path).map(|e| e.oid.as_str()) {
            Some(oid) if Some(oid) == op.after.as_deref() => {}
            None if op.after.is_none() => {}
            Some(oid) if Some(oid) == op.before.as_deref() => remaining.push(op.clone()),
            None if op.before.is_none() => remaining.push(op.clone()),
            _ => clashes.push(op.path.clone()),
        }
    }
    // Mode-only changes have the same content on both sides; the check above cannot tell
    // whether they were done, so they are written again (idempotent).
    for op in &ops {
        if op.mode_only
            && !remaining.iter().any(|r| r.path == op.path)
            && !clashes.contains(&op.path)
        {
            remaining.push(op.clone());
        }
    }
    if !clashes.is_empty() {
        return Ok(Outcome::Conflict {
            detail: format!(
                "an apply to {} was interrupted, and these files changed since: {}",
                dir.display(),
                clashes.join(", ")
            ),
            files: clashes,
        });
    }
    if !remaining.is_empty() {
        write_ops(dir, &prefix, &pending.merged, &remaining).await?;
    }
    if let Some(bad) = verify(dir, &pending).await? {
        return Ok(Outcome::Conflict {
            detail: format!(
                "the interrupted apply could not be finished: {} did not come out as planned",
                bad.join(", ")
            ),
            files: bad,
        });
    }
    let files = pending.files.clone();
    let own_changes = pending.own_changes.clone();
    record_applied(
        state,
        state_path,
        &pending.result,
        &pending.merged,
        files.clone(),
    )?;
    let rerun = rerun(dir, &own_changes, verifier).await;
    Ok(Outcome::Applied {
        rerun,
        result: pending.result,
        files,
        checked_in_dir: own_changes.is_empty(),
        own_changes,
    })
}

fn record_applied(
    state: &mut State,
    state_path: &Path,
    result: &str,
    tree: &str,
    files: Vec<String>,
) -> Result<(), CoreError> {
    state.applied = Some(Applied {
        result: result.to_owned(),
        tree: tree.to_owned(),
        at: Utc::now(),
        files,
    });
    state.pending = None;
    state.write(state_path)
}

/// Whether every planned path is in its after state in the working copy. `Some` names those
/// that are not.
async fn verify(dir: &Path, pending: &Pending) -> Result<Option<Vec<String>>, CoreError> {
    let now = current_tree(dir).await?;
    let prefix = prefix_of(dir).await?;
    let ops = ops_between(dir, &prefix, &pending.current, &pending.merged).await?;
    let entries = entries(dir, &now).await?;
    let mut bad = Vec::new();
    for op in &ops {
        let entry = entries.get(&op.path);
        match (entry, &op.after) {
            (None, None) => {}
            (Some(entry), Some(after)) if &entry.oid == after => {
                if op.mode_only && !entry.mode_ok(&op.mode) {
                    bad.push(op.path.clone());
                }
            }
            _ => bad.push(op.path.clone()),
        }
    }
    Ok((!bad.is_empty()).then_some(bad))
}
