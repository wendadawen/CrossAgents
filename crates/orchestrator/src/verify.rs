//! Acceptance checks, run by the hub itself.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::CheckResult;
use crossagents_core::exec;
use crossagents_core::process;
#[cfg(windows)]
use crossagents_core::process::NoWindow;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::workspace::{process_env, worktree_run_env};

/// Decides whether a task's result is acceptable.
#[async_trait]
pub(crate) trait Verifier: Send + Sync {
    async fn check(&self, dir: &Path, commands: &[String]) -> Vec<CheckResult>;

    /// How long one command of [`Self::check`] may take.
    fn default_timeout(&self) -> Duration {
        Duration::from_secs(600)
    }

    /// `check` with each command's time limit given (the project's run checks).
    async fn check_within(
        &self,
        dir: &Path,
        commands: &[String],
        _timeout: Duration,
    ) -> Vec<CheckResult> {
        self.check(dir, commands).await
    }

    /// `check_within` with what the commands are told about the change they check
    /// (`project::check_env`: the changed files, the base, the level).
    async fn check_with(
        &self,
        dir: &Path,
        commands: &[String],
        timeout: Duration,
        _env: &[(String, String)],
    ) -> Vec<CheckResult> {
        self.check_within(dir, commands, timeout).await
    }
}

/// Runs each acceptance command in the system shell; all must exit 0. Stops at the first
/// failure, since later checks usually depend on earlier ones.
///
/// In a run worktree the entire check group holds the project's declared resources. Checks
/// and independent executors requesting these resources wait for one another.
#[derive(Debug, Clone)]
pub(crate) struct ShellVerifier {
    pub timeout: Duration,
    pub max_output: usize,
    /// Where runs' worktrees live: checks in one get the environment the run's agents there
    /// do (`workspace::worktree_env`).
    pub worktrees: Option<PathBuf>,
    /// Where the executor's lock files live (`<home>/locks`).
    /// `None` runs the checks without holding anything: for a directory outside the
    /// worktrees, or a check that declares no resources, that is what happens anyway.
    pub locks: Option<PathBuf>,
    /// The common user-tool directories appended to a check's `PATH` when they exist
    /// (`workspace::worktree_env`); empty leaves them out.
    pub tool_dirs: Vec<PathBuf>,
}

impl Default for ShellVerifier {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            max_output: 8_000,
            worktrees: None,
            locks: None,
            tool_dirs: Vec::new(),
        }
    }
}

/// `command` in the system shell. On Windows the command line is written out as is, not
/// through `arg`: that escapes the command's quotes as `\"`, which cmd does not understand and
/// hands to the program unchanged (`powershell -Command "exit 7"` printed `exit 7` and passed).
/// `/S` makes cmd strip only the outer pair of quotes added here; `/D` skips AutoRun.
#[cfg(windows)]
fn shell(command: &str) -> Command {
    let mut cmd = Command::new("cmd");
    cmd.raw_arg(format!("/D /S /C \"{command}\"")).no_window();
    cmd
}

#[cfg(not(windows))]
fn shell(command: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd
}

/// A failed check's output, with a word on what the exit code means when the command said
/// nothing useful: a program that is not there fails silently on Windows (9009, also what
/// the Microsoft Store's `python` placeholder returns).
fn explain(code: Option<i32>, output: String) -> String {
    let note = match code {
        Some(9009) => {
            "exit 9009 can indicate a program missing from PATH; on Windows, `python` may be only the Microsoft Store placeholder"
        }
        Some(127) if output.is_empty() => "exit 127 can indicate a program not found on PATH",
        _ if output.is_empty() => "the command printed nothing",
        _ => return output,
    };
    if output.is_empty() {
        format!("({note})")
    } else {
        format!("{output}\n({note})")
    }
}

async fn read_pipe(
    pipe: Option<impl tokio::io::AsyncRead + Unpin>,
    output: &mut Vec<u8>,
    stream: &str,
) -> std::io::Result<usize> {
    let mut pipe = pipe.ok_or_else(|| std::io::Error::other(format!("check {stream} is not piped")))?;
    pipe.read_to_end(output).await
}

/// Capture the streams and observe the root independently: a descendant can hold an
/// output pipe open long after the root has exited.
async fn observe_command(
    mut child: tokio::process::Child,
    mut tree: process::Tree,
    timeout: Duration,
    max_output: usize,
) -> (exec::ExecutionOutcome, String) {
    let deadline = tokio::time::Instant::now() + timeout;
    let pid = tree.pid();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut status = None;
    let read = tokio::time::timeout_at(deadline, async {
        let (_, stdout, stderr) = tokio::join!(
            async { status = Some(child.wait().await) },
            read_pipe(stdout, &mut out, "stdout"),
            read_pipe(stderr, &mut err, "stderr"),
        );
        stdout.and(stderr)
    })
    .await;
    let root = status
        .as_ref()
        .and_then(|s| s.as_ref().ok())
        .map(|s| exec::RootExit::from(*s));
    let grace = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .min(exec::LEFTOVER_GRACE);
    let ((outcome, ended), diagnostic) = if read.is_err() && root.is_none() {
        (
            exec::stop_observed(&mut child, &mut tree, exec::StopReason::TimedOut).await,
            Some(format!("timed out after {}s", timeout.as_secs())),
        )
    } else {
        let (completion, diagnostic) = match (read, status) {
            (Err(_), _) => (
                exec::Completion::TimedOut {
                    phase: exec::ExecutionPhase::Drain,
                },
                Some(format!(
                    "timed out after {}s collecting output",
                    timeout.as_secs()
                )),
            ),
            (Ok(_), Some(Err(error))) => (
                exec::Completion::Unknown {
                    phase: exec::ExecutionPhase::Running,
                    reason: exec::UnknownReason::WaitFailure,
                },
                Some(format!("failed to wait for command: {error}")),
            ),
            (Ok(Err(error)), _) => (
                exec::Completion::Unknown {
                    phase: exec::ExecutionPhase::Drain,
                    reason: exec::UnknownReason::OutputFailure,
                },
                Some(format!("failed to collect command output: {error}")),
            ),
            (Ok(Ok(_)), _) => (exec::Completion::Finished, None),
        };
        (
            exec::finish_observed(
                pid,
                root.unwrap_or(exec::RootExit::Unknown),
                completion,
                &mut tree,
                grace,
            )
            .await,
            diagnostic,
        )
    };
    let mut output = diagnostic.unwrap_or_else(|| {
        let mut text = String::from_utf8_lossy(&out).into_owned();
        text.push_str(&String::from_utf8_lossy(&err));
        if outcome.passed() {
            tail(text.trim(), max_output)
        } else {
            explain(outcome.exit_code(), failure_output(text.trim(), max_output))
        }
    });
    match ended {
        Ok(0) => {}
        Ok(left) => tracing::info!(left, "ended what a check left running after it finished"),
        Err(error) => {
            tracing::warn!(%error, "cannot wait for a check's processes to end");
            tree.kill();
            let _ = child.start_kill();
            output.push_str(&format!("\nprocess-tree cleanup unconfirmed: {error}"));
        }
    }
    (outcome, output)
}

/// What in a tool's output names a failure, across the usual test runners and compilers
/// (cargo/libtest, rustc, tsc, node, jest/vitest, pytest, go test, TAP). Matched as is.
const FAILURE_MARKERS: &[&str] = &[
    "panicked at",
    "FAILED",
    "--- FAIL",
    "FAIL:",
    "error[",
    "error:",
    "Error:",
    "error TS",
    "AssertionError",
    "assertion failed",
    "assertion `",
    "not ok ",
    "✖",
    "✗",
    "✕",
    "Traceback",
];

/// Whether `line` names a failure (see [`FAILURE_MARKERS`]).
fn names_a_failure(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("FAIL ")
        || line.starts_with("E   ")
        || FAILURE_MARKERS.iter().any(|m| line.contains(m))
}

/// How many lines the failure summary keeps at most, and how long each may be.
const SUMMARY_LINES: usize = 40;
const SUMMARY_LINE_CHARS: usize = 300;

/// A failed check's output cut to `max`: first the lines that name what failed (a test that
/// panicked and its message, a `FAILED` test, a compiler error), wherever they are, then the
/// end of the output. Keeping only the end lost the failing test's name whenever a long run
/// printed more after it, and the check had to be run again to find out.
fn failure_output(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    // The summary takes at most a third; what the tail shows already is not repeated.
    let budget = max / 3;
    let tail_start = text.len().saturating_sub(max - budget);
    let mut summary: Vec<String> = Vec::new();
    let mut used = 0;
    let mut offset = 0;
    let mut context: usize = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        if start >= tail_start || summary.len() >= SUMMARY_LINES {
            break;
        }
        let line = line.trim_end();
        let wanted = names_a_failure(line);
        if !(wanted || context > 0) || line.trim().is_empty() {
            context = context.saturating_sub(1);
            continue;
        }
        // A panic's message is on the lines after it.
        context = if line.contains("panicked at") {
            3
        } else {
            context.saturating_sub(1)
        };
        let line: String = line.chars().take(SUMMARY_LINE_CHARS).collect();
        if summary.contains(&line) {
            continue;
        }
        if used + line.len() + 1 > budget {
            break;
        }
        used += line.len() + 1;
        summary.push(line);
    }
    if summary.is_empty() {
        return tail(text, max);
    }
    format!(
        "what failed, from the whole output:\n{}\n\n{}",
        summary.join("\n"),
        tail(text, max - budget)
    )
}

/// Keeps the end of long output, where errors usually are.
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…(truncated)\n{}", &text[start..])
}

#[async_trait]
impl Verifier for ShellVerifier {
    async fn check(&self, dir: &Path, commands: &[String]) -> Vec<CheckResult> {
        self.check_within(dir, commands, self.timeout).await
    }

    fn default_timeout(&self) -> Duration {
        self.timeout
    }

    async fn check_within(
        &self,
        dir: &Path,
        commands: &[String],
        timeout: Duration,
    ) -> Vec<CheckResult> {
        self.check_with(dir, commands, timeout, &[]).await
    }

    async fn check_with(
        &self,
        dir: &Path,
        commands: &[String],
        timeout: Duration,
        env: &[(String, String)],
    ) -> Vec<CheckResult> {
        let commands: Vec<&String> = commands.iter().filter(|c| !c.trim().is_empty()).collect();
        if commands.is_empty() {
            return Vec::new();
        }
        // One acquisition for the whole group: the checks in a checkout take turns with
        // whatever else works there (an agent's `crossagents exec`, another check), not with
        // each other.
        let worktrees = self.worktrees.clone();
        let dir_buf = dir.to_path_buf();
        let config = tokio::task::spawn_blocking(move || match worktrees.as_deref() {
            Some(root) => worktree_run_env(root, &dir_buf),
            None => Ok(None),
        })
        .await;
        let config = match config {
            Ok(Ok(config)) => config,
            bad => {
                let reason = match &bad {
                    Err(error) if error.is_cancelled() => exec::NotStartedReason::Cancelled,
                    _ => exec::NotStartedReason::ResolutionFailure,
                };
                return vec![CheckResult::new(
                    commands[0].clone(),
                    exec::ExecutionReceipt::new(exec::ExecutionOutcome::not_started(
                        exec::ExecutionPhase::Resolve,
                        reason,
                    )),
                    format!("cannot resolve project execution environment: {bad:?}"),
                )];
            }
        };
        let project_env = config
            .as_ref()
            .map(|config| process_env(config, &self.tool_dirs))
            .unwrap_or_default();
        let resources = config.as_ref().map(resources_in).unwrap_or_default();
        let request = exec::Request {
            resources,
            command: commands
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(" && "),
            agent: Some("the hub".to_owned()),
            run: None,
            timeout,
            notice_every: exec::DEFAULT_NOTICE_EVERY,
        };
        let mut held = match (&self.locks, request.resources.is_empty()) {
            (Some(locks), false) => match exec::acquire(locks, &request, |line| {
                // Somebody else builds in this checkout: that is a wait, not a failure.
                tracing::info!(target: "crossagents::locks", "{line}");
            })
            .await
            {
                Ok(held) => Some(held),
                Err(error) => return vec![without_lock(commands[0], error)],
            },
            _ => None,
        };
        let mut results = Vec::new();
        for command in commands {
            let mut cmd = shell(command);
            cmd.envs(project_env.iter().map(|(k, v)| (k, v)));
            cmd.envs(env.iter().map(|(k, v)| (k, v)));
            cmd.env_remove(exec::HELD_ENV);
            // A nested executor must use the same lock namespace as this verifier.
            if let Some(home) = self.locks.as_deref().and_then(Path::parent) {
                cmd.env("CROSSAGENTS_HUB_HOME", home);
            }
            cmd.current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            // Under the locks the tree is the executor's (`exec::spawn`), which refuses to run
            // a command it cannot follow to its end, since the lock is let go only then.
            // Without resources the whole tree still goes when the check ends, times out or
            // fails: killing the shell alone left what it started still writing to the
            // worktree.
            let started = match held.as_mut() {
                Some(held) => exec::spawn_observed(held, &mut cmd),
                None => process::spawn_tree_observed(&mut cmd),
            };
            let (outcome, output) = match started {
                Err(error) => (
                    exec::ExecutionOutcome::from_spawn_failure(&error),
                    format!("cannot start: {error}"),
                ),
                Ok((child, tree)) => observe_command(child, tree, timeout, self.max_output).await,
            };
            let result = CheckResult::new(
                command.clone(),
                exec::ExecutionReceipt::new(outcome),
                output,
            );
            let passed = result.passed();
            results.push(result);
            if !passed {
                break;
            }
        }
        results
    }
}

/// The same declared resources and resolved paths are used in the child environment and
/// the verifier request.
fn resources_in(env: &crate::project::RunEnv) -> Vec<exec::Resource> {
    env.resources
        .iter()
        .map(|resource| {
            exec::Resource::new(
                resource.name.clone(),
                resource.path.clone(),
                resource.access,
            )
        })
        .collect()
}

/// The group could not get the checkout's resources, so no command ran. A timeout says who
/// held them: waiting for another build is not a failure of the change being checked.
fn without_lock(command: &str, error: exec::ExecError) -> CheckResult {
    let outcome = exec::ExecutionOutcome::from_acquire_error(&error);
    let output = match error {
        error @ exec::ExecError::Timeout { .. } => format!(
            "none of the checks ran: {error}. This is not a problem in the change; wait for \
             it to finish, then run the checks again."
        ),
        error => format!("cannot take the checkout's resources: {error}"),
    };
    CheckResult::new(
        command.to_owned(),
        exec::ExecutionReceipt::new(outcome),
        output,
    )
}

/// One command in `dir` with its own time limit, holding the resources declared by a run worktree.
/// Never fails: problems are in the result.
pub(crate) async fn run_command(
    dir: &Path,
    command: &str,
    verifier: &ShellVerifier,
) -> CheckResult {
    let mut results = verifier.check(dir, &[command.to_owned()]).await;
    results
        .pop()
        .unwrap_or_else(|| invalid_command(command.to_owned(), "empty command".into()))
}

pub(crate) fn invalid_command(command: String, output: String) -> CheckResult {
    CheckResult::new(
        command,
        exec::ExecutionReceipt::new(exec::ExecutionOutcome::not_started(
            exec::ExecutionPhase::Resolve,
            exec::NotStartedReason::InvalidRequest,
        )),
        output,
    )
}

#[cfg(test)]
pub(crate) fn test_check(command: String, code: i32, output: String) -> CheckResult {
    CheckResult::new(
        command,
        exec::ExecutionReceipt::new(exec::ExecutionOutcome::Started {
            pid: None,
            root: exec::RootExit::Exited { code },
            tree: exec::TreeDisposition::Empty,
            completion: exec::Completion::Finished,
        }),
        output,
    )
}

pub(crate) fn all_passed(results: &[CheckResult]) -> bool {
    !results.is_empty() && results.iter().all(|r| r.passed())
}

#[cfg(test)]
mod tests;
