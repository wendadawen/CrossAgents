//! Git command execution, index staging, and commit attribution.

use std::path::Path;

use crossagents_core::CoreError;
use crossagents_core::process::NoWindow;
use tokio::process::Command;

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
pub(super) async fn add_changes(path: &Path, extra: &[&str]) -> Result<(), CoreError> {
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
pub(super) fn without_ai_attribution(message: &str) -> String {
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
pub(super) async fn git_locked(dir: &Path, args: &[&str]) -> Result<String, CoreError> {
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

pub(super) fn path_arg(path: &Path) -> String {
    path.display().to_string()
}
