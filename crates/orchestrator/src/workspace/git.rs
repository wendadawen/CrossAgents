use std::path::{Path, PathBuf};

use async_trait::async_trait;
use crossagents_core::process::NoWindow;
use crossagents_core::{CoreError, LandMode};
use tokio::process::Command;

use super::{ReviewWorkspace, Synced, WorkspaceProvider};

/// Bytes of conflict hunks a failed merge reports.
const CONFLICT_DETAIL: usize = 4_000;

pub(crate) struct GitWorkspaces;

/// Untracked files the hub never adds: caches and build output an agent's commands leave
/// behind, which a repository without a .gitignore would otherwise take into its history.
/// Tracked files are committed as they are.
pub(crate) const NEVER_ADDED: [&str; 8] = [
    ":(exclude,glob)**/__pycache__/**",
    ":(exclude,glob)**/*.py[co]",
    ":(exclude,glob)**/.pytest_cache/**",
    ":(exclude,glob)**/.mypy_cache/**",
    ":(exclude,glob)**/.ruff_cache/**",
    ":(exclude,glob)**/node_modules/**",
    ":(exclude,glob)**/.DS_Store",
    ":(exclude,glob)**/Thumbs.db",
];

/// `git add` for every change in `path`: tracked files as they are, new files but for
/// [`NEVER_ADDED`]. `extra` goes before the pathspec (`--intent-to-add`).
async fn add_changes(path: &Path, extra: &[&str]) -> Result<(), CoreError> {
    let mut tracked = vec!["add", "-u"];
    tracked.extend(extra);
    git_locked(path, &tracked).await?;
    let mut args = vec!["add", "-A"];
    args.extend(extra);
    args.extend(["--", "."]);
    args.extend(NEVER_ADDED);
    git_locked(path, &args).await?;
    Ok(())
}

/// The identity the hub commits as only when the repository has none of its own: a commit
/// in someone's repository is theirs, made with the `user.name` / `user.email` git resolves
/// there (the repository's, else the person's global one), never under a tool's name.
pub(super) const FALLBACK_AUTHOR: [&str; 4] = [
    "-c",
    "user.name=CrossAgents",
    "-c",
    "user.email=crossagents@localhost",
];

/// The `-c` arguments a commit in `dir` needs: none when git already knows who commits
/// there, [`FALLBACK_AUTHOR`] otherwise (a fresh machine with no identity would refuse to
/// commit at all).
pub(crate) async fn author_args(dir: &Path) -> Vec<&'static str> {
    let set = |key: &'static str| async move {
        git(dir, &["config", "--get", key])
            .await
            .is_ok_and(|value| !value.trim().is_empty())
    };
    if set("user.name").await && set("user.email").await {
        Vec::new()
    } else {
        FALLBACK_AUTHOR.to_vec()
    }
}

/// `message` without the lines that credit a tool rather than a person: `Co-authored-by:`
/// trailers for AI agents or the hub's own addresses, and "Generated with …" signatures.
/// Commits the hub makes carry the person's name alone, whatever an agent wrote.
pub(crate) fn without_ai_attribution(message: &str) -> String {
    let kept: Vec<&str> = message
        .lines()
        .filter(|line| !is_ai_attribution(line))
        .collect();
    let mut out = kept.join("\n").trim_end().to_owned();
    if message.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn is_ai_attribution(line: &str) -> bool {
    // A signature starts the line: "🤖 Generated with …" or "Generated with [Tool](link)",
    // not a sentence (or a wrapped line) that happens to say it.
    let start = line.trim_end().to_ascii_lowercase();
    if (start.starts_with('🤖') && start.contains("generated with"))
        || start.starts_with("generated with [")
    {
        return true;
    }
    let lower = line.trim().to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("co-authored-by:") else {
        return false;
    };
    const MARKS: [&str; 12] = [
        "anthropic.com",
        "openai.com",
        "@google.com",
        "crossagents@localhost",
        "claude",
        "codex",
        "gemini",
        "copilot",
        "cursor",
        "antigravity",
        "codebuddy",
        "noreply@",
    ];
    MARKS.iter().any(|mark| rest.contains(mark))
}

/// Before landing in someone's own checkout of `base`: what they have not committed stays
/// as it is, so landing goes ahead unless it would get mixed up with that. Staged changes
/// always stop it (the land commit would take them along), and so do edited or untracked
/// files that the branch changes too. Everything else is left alone by the merge.
async fn check_checkout(repo: &Path, base: &str, branch: &str) -> Result<(), CoreError> {
    let list = |text: String| -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    };
    const PLAIN: [&str; 2] = ["-c", "core.quotePath=false"];
    let run = |args: &'static [&'static str]| async move {
        let mut all = PLAIN.to_vec();
        all.extend_from_slice(args);
        git(repo, &all).await
    };
    let staged = list(run(&["diff", "--cached", "--name-only"]).await?);
    if !staged.is_empty() {
        return Err(CoreError::Conflict(format!(
            "{} has staged changes on {base}; landing would commit them too. Landing refused. Call run_finish and report that the result remains on {branch} for the person to land. Do not retry landing or commit, unstage, stash or discard the person's changes:\n{}",
            repo.display(),
            staged.join("\n")
        )));
    }
    let edited = list(run(&["diff", "--name-only"]).await?);
    let untracked = list(run(&["ls-files", "--others", "--exclude-standard"]).await?);
    if edited.is_empty() && untracked.is_empty() {
        return Ok(());
    }
    // What the merge brings in: the branch's side since it left base, renames as both names.
    let range = format!("HEAD...{branch}");
    let mut args = PLAIN.to_vec();
    args.extend(["diff", "--name-only", "--no-renames", &range]);
    let incoming: std::collections::HashSet<String> =
        list(git(repo, &args).await?).into_iter().collect();
    let clash: Vec<&str> = edited
        .iter()
        .chain(&untracked)
        .filter(|file| incoming.contains(*file))
        .map(String::as_str)
        .collect();
    if clash.is_empty() {
        return Ok(());
    }
    Err(CoreError::Conflict(format!(
        "{} has uncommitted changes on {base} in files that {branch} also changes. Landing refused. Call run_finish and report that the result remains on {branch} for the person to land. Do not retry landing or commit, stash or discard the person's changes:\n{}",
        repo.display(),
        clash.join("\n")
    )))
}

pub(super) async fn git(dir: &Path, args: &[&str]) -> Result<String, CoreError> {
    let output = Command::new(crossagents_core::process::git_program())
        .no_window()
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| CoreError::Agent(format!("cannot run git: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(CoreError::Agent(format!(
            "git {} failed: {}",
            args.join(" "),
            if stderr.is_empty() { stdout } else { stderr }
        )))
    }
}

/// Like [`git`], waiting (up to two seconds) while another git process holds the
/// checkout's index: the hub commits a reported task in the background while others may
/// look at its diff.
async fn git_locked(dir: &Path, args: &[&str]) -> Result<String, CoreError> {
    let mut tries = 0;
    loop {
        match git(dir, args).await {
            Err(err) if err.to_string().contains("index.lock") && tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            other => return other,
        }
    }
}

fn path_arg(path: &Path) -> String {
    path.display().to_string()
}

/// Merges `branch` into the checkout at `into`. A conflict is undone and comes back as the
/// conflicting files and their hunks (cut to [`CONFLICT_DETAIL`]); other failures are errors.
async fn merge_or_undo(
    into: &Path,
    branch: &str,
    message: &str,
) -> Result<Result<(), (Vec<String>, String)>, CoreError> {
    let message = without_ai_attribution(message);
    let mut args: Vec<&str> = author_args(into).await;
    args.extend([
        "merge",
        "--no-ff",
        "--no-verify",
        "-q",
        "-m",
        &message,
        branch,
    ]);
    let Err(err) = git(into, &args).await else {
        return Ok(Ok(()));
    };
    // Say what conflicts before putting the tree back.
    let files: Vec<String> = git(into, &["diff", "--name-only", "--diff-filter=U"])
        .await
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let mut hunks = git(into, &["diff"]).await.unwrap_or_default();
    if hunks.len() > CONFLICT_DETAIL {
        let mut end = CONFLICT_DETAIL;
        while !hunks.is_char_boundary(end) {
            end -= 1;
        }
        hunks.truncate(end);
        hunks.push_str("\n…");
    }
    let _ = git(into, &["merge", "--abort"]).await;
    if files.is_empty() {
        return Err(CoreError::Conflict(format!(
            "merge of {branch} failed: {err}"
        )));
    }
    Ok(Err((files, hunks)))
}

#[async_trait]
impl WorkspaceProvider for GitWorkspaces {
    async fn create_branch(&self, path: &Path, branch: &str, base: &str) -> Result<(), CoreError> {
        git_locked(path, &["checkout", "-b", branch, base]).await?;
        Ok(())
    }
    async fn versioned(&self, dir: &Path) -> bool {
        git(dir, &["rev-parse", "--verify", "-q", "HEAD"])
            .await
            .is_ok()
    }

    async fn current_branch(&self, repo: &Path) -> Result<String, CoreError> {
        let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .map_err(|e| {
                CoreError::Conflict(format!(
                    "{} must be a git repository with at least one commit ({e})",
                    repo.display()
                ))
            })?;
        if branch == "HEAD" {
            return Err(CoreError::Conflict(format!(
                "{} is in detached HEAD state; check out a branch first",
                repo.display()
            )));
        }
        Ok(branch)
    }

    async fn create(
        &self,
        repo: &Path,
        branch: &str,
        base: &str,
        path: &Path,
    ) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        git(
            repo,
            &["worktree", "add", "-b", branch, &path_arg(path), base],
        )
        .await?;
        Ok(())
    }

    async fn create_review(&self, repo: &Path, review: &ReviewWorkspace) -> Result<(), CoreError> {
        if let Some(parent) = review.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|err| CoreError::Storage(err.to_string()))?;
        }
        if tokio::fs::try_exists(&review.path)
            .await
            .map_err(|err| CoreError::Storage(err.to_string()))?
        {
            return Err(CoreError::Conflict("review checkout already exists".into()));
        }
        git(
            repo,
            &[
                "worktree",
                "add",
                "--force",
                "--detach",
                &path_arg(&review.path),
                &review.sha,
            ],
        )
        .await?;
        if self.head(&review.path).await? != review.sha {
            return Err(CoreError::Conflict(
                "review checkout is not at its issued commit".into(),
            ));
        }
        self.validate_review(repo, review).await
    }

    async fn validate_review(
        &self,
        repo: &Path,
        review: &ReviewWorkspace,
    ) -> Result<(), CoreError> {
        let path = &review.path;
        let root = git(path, &["rev-parse", "--show-toplevel"]).await?;
        let actual = tokio::fs::canonicalize(path)
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let root = tokio::fs::canonicalize(Path::new(&root))
            .await
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let common_args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let repo_common = git(repo, &common_args).await?;
        let review_common = git(path, &common_args).await?;
        let repo_common =
            dunce::canonicalize(repo_common).map_err(|e| CoreError::Storage(e.to_string()))?;
        let review_common =
            dunce::canonicalize(review_common).map_err(|e| CoreError::Storage(e.to_string()))?;
        if actual != root
            || repo_common != review_common
            || git(path, &["rev-parse", "--abbrev-ref", "HEAD"]).await? != "HEAD"
            || git(path, &["merge-base", "HEAD", &review.sha]).await? != review.sha
        {
            return Err(CoreError::Conflict(
                "review checkout no longer matches its issued commit and repository".into(),
            ));
        }
        Ok(())
    }

    async fn commit_all(&self, path: &Path, message: &str) -> Result<bool, CoreError> {
        add_changes(path, &[]).await?;
        let staged = git(path, &["diff", "--cached", "--name-only"]).await?;
        if staged.is_empty() {
            return Ok(false);
        }
        let message = without_ai_attribution(message);
        let mut args: Vec<&str> = author_args(path).await;
        args.extend(["commit", "--no-verify", "-q", "-m", &message]);
        git_locked(path, &args).await?;
        Ok(true)
    }

    async fn diff_stat(&self, path: &Path, base: &str) -> Result<String, CoreError> {
        add_changes(path, &["--intent-to-add"]).await?;
        let merge_base = git(path, &["merge-base", base, "HEAD"]).await?;
        git(path, &["diff", "--stat", &merge_base]).await
    }

    async fn diff(&self, path: &Path, base: &str, paths: &[String]) -> Result<String, CoreError> {
        // Record new files as "intended to add" so they show up; nothing is staged. The
        // worktree's index may be busy for a moment (the hub commits a reported task in the
        // background): wait for it rather than fail.
        add_changes(path, &["--intent-to-add"]).await?;
        let merge_base = git(path, &["merge-base", base, "HEAD"]).await?;
        let mut args = vec!["diff", merge_base.as_str()];
        if !paths.is_empty() {
            args.push("--");
            args.extend(paths.iter().map(String::as_str));
        }
        git(path, &args).await
    }

    async fn branch_diff(
        &self,
        repo: &Path,
        base: &str,
        branch: &str,
    ) -> Result<String, CoreError> {
        git(repo, &["diff", &format!("{base}...{branch}")]).await
    }

    async fn merge(&self, into: &Path, branch: &str, message: &str) -> Result<(), CoreError> {
        match merge_or_undo(into, branch, message).await? {
            Ok(()) => Ok(()),
            Err((files, hunks)) => Err(CoreError::Conflict(format!(
                "merge of {branch} conflicts in:\n{}\n\n{hunks}",
                files.join("\n")
            ))),
        }
    }

    async fn contains_commit(
        &self,
        repo: &Path,
        branch: &str,
        sha: &str,
    ) -> Result<bool, CoreError> {
        let base_ref = format!("refs/heads/{branch}");
        let ancestor = git(repo, &["merge-base", &base_ref, sha]).await?;
        Ok(ancestor == sha)
    }

    async fn checkout(&self, repo: &Path, branch: &str, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        git(repo, &["worktree", "add", &path_arg(path), branch]).await?;
        Ok(())
    }

    async fn sync_base(&self, into: &Path, base: &str) -> Result<Synced, CoreError> {
        let behind = git(into, &["rev-list", "--count", &format!("HEAD..{base}")]).await?;
        if behind.trim() == "0" {
            return Ok(Synced::UpToDate);
        }
        let message = format!("crossagents: bring {base} into the run before landing");
        Ok(match merge_or_undo(into, base, &message).await? {
            Ok(()) => Synced::Merged,
            Err((files, detail)) => Synced::Conflicts { files, detail },
        })
    }

    async fn land(
        &self,
        repo: &Path,
        base: &str,
        branch: &str,
        mode: LandMode,
        message: &str,
    ) -> Result<String, CoreError> {
        let cleaned = without_ai_attribution(message);
        let message = cleaned.as_str();
        if mode == LandMode::Pr {
            git(repo, &["push", "-u", "origin", branch]).await?;
            let output = Command::new("gh")
                .no_window()
                .args([
                    "pr", "create", "--base", base, "--head", branch, "--title", message, "--body",
                    message,
                ])
                .current_dir(repo)
                .output()
                .await
                .map_err(|e| CoreError::Agent(format!("cannot run gh: {e}")))?;
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !output.status.success() {
                return Err(CoreError::Agent(format!(
                    "gh pr create failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            return Ok(text.lines().last().unwrap_or_default().to_owned());
        }
        // Merge where base is checked out (unless that would touch work not committed
        // there), else in a temporary worktree of base.
        let here = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await? == base;
        let temp = if here {
            check_checkout(repo, base, branch).await?;
            None
        } else {
            let dir = tempfile_dir(repo).await?;
            git(repo, &["worktree", "add", &path_arg(&dir), base])
                .await
                .map_err(|e| {
                    CoreError::Conflict(format!("cannot check out {base} to land on it: {e}"))
                })?;
            Some(dir)
        };
        let dir = temp.clone().unwrap_or_else(|| repo.to_path_buf());
        let result = async {
            let mut args: Vec<&str> = author_args(&dir).await;
            match mode {
                LandMode::Merge => args.extend([
                    "merge",
                    "--no-ff",
                    "--no-verify",
                    "-q",
                    "-m",
                    message,
                    branch,
                ]),
                _ => args.extend(["merge", "--squash", "-q", branch]),
            }
            if let Err(err) = git(&dir, &args).await {
                let _ = git(&dir, &["merge", "--abort"]).await;
                let _ = git(&dir, &["reset", "--merge"]).await;
                return Err(CoreError::Conflict(format!(
                    "cannot land {branch} on {base}: {err}"
                )));
            }
            if mode == LandMode::Squash {
                let mut args: Vec<&str> = author_args(&dir).await;
                args.extend(["commit", "--no-verify", "-q", "-m", message]);
                git(&dir, &args).await?;
            }
            git(&dir, &["rev-parse", "HEAD"]).await
        }
        .await;
        if let Some(dir) = temp {
            let _ = git(repo, &["worktree", "remove", "--force", &path_arg(&dir)]).await;
        }
        result
    }

    async fn remove(
        &self,
        repo: &Path,
        path: &Path,
        branch: Option<&str>,
    ) -> Result<(), CoreError> {
        if tokio::fs::try_exists(path).await.unwrap_or(false) {
            git(repo, &["worktree", "remove", "--force", &path_arg(path)]).await?;
        }
        if let Some(branch) = branch {
            git(repo, &["branch", "-D", branch]).await?;
        }
        Ok(())
    }

    async fn prune(&self, repo: &Path) -> Result<(), CoreError> {
        git(repo, &["worktree", "prune"]).await?;
        Ok(())
    }

    async fn has_branch(&self, repo: &Path, branch: &str) -> bool {
        git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/{branch}"),
            ],
        )
        .await
        .is_ok()
    }

    async fn delete_branch(&self, repo: &Path, branch: &str) -> Result<(), CoreError> {
        if git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/{branch}"),
            ],
        )
        .await
        .is_err()
        {
            return Ok(());
        }
        git(repo, &["branch", "-D", branch]).await?;
        Ok(())
    }

    async fn uncommitted(&self, path: &Path) -> Result<Vec<String>, CoreError> {
        // `XY <path>`, a rename as `<old> -> <new>`; unquoted so a path is readable.
        let out = git(
            path,
            &["-c", "core.quotePath=false", "status", "--porcelain"],
        )
        .await?;
        // `git` trims the output, which takes the first line's leading blank status column:
        // split at the space after the status letters rather than at a fixed column.
        Ok(out
            .lines()
            .filter_map(|line| line.trim_start().split_once(' ').map(|(_, rest)| rest))
            .map(|rest| rest.rsplit(" -> ").next().unwrap_or(rest).trim())
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect())
    }

    async fn changed_files(&self, path: &Path, base: &str) -> Result<Vec<String>, CoreError> {
        let merge_base = git(path, &["merge-base", base, "HEAD"]).await?;
        let tracked = git(
            path,
            &[
                "-c",
                "core.quotePath=false",
                "diff",
                "--name-only",
                &merge_base,
            ],
        )
        .await?;
        let mut files: Vec<String> = tracked.lines().map(str::to_owned).collect();
        // Tracked files already contribute their net diff against the base. Only
        // untracked files need adding here; unioning all dirty paths would report a
        // tracked edit which restores the base content as a net change.
        let untracked = git(path, &["-c", "core.quotePath=false", "ls-files", "--others", "--exclude-standard"]).await?;
        for file in untracked.lines() {
            if !files.iter().any(|path| path == file) {
                files.push(file.to_owned());
            }
        }
        Ok(files)
    }

    async fn resolve_commit(&self, repo: &Path, reference: &str) -> Result<String, CoreError> {
        git(repo, &["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")]).await
    }

    async fn branch_head(&self, repo: &Path, branch: &str) -> Result<String, CoreError> {
        git(repo, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).await
    }

    async fn head(&self, path: &Path) -> Result<String, CoreError> {
        git(path, &["rev-parse", "HEAD"]).await
    }
}

/// A fresh directory next to the repository's git dir for a temporary worktree.
async fn tempfile_dir(repo: &Path) -> Result<PathBuf, CoreError> {
    let base = std::env::temp_dir().join("crossagents-land");
    tokio::fs::create_dir_all(&base)
        .await
        .map_err(|e| CoreError::Storage(e.to_string()))?;
    let name = format!(
        "{}-{}",
        repo.file_name().and_then(|n| n.to_str()).unwrap_or("repo"),
        std::process::id()
    );
    let mut dir = base.join(&name);
    let mut n = 0;
    while tokio::fs::try_exists(&dir).await.unwrap_or(false) {
        n += 1;
        dir = base.join(format!("{name}-{n}"));
    }
    Ok(dir)
}
