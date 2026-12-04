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
    let mut stdout = child.stdout.take().expect("check stdout is piped");
    let mut stderr = child.stderr.take().expect("check stderr is piped");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut status = None;
    let read = tokio::time::timeout_at(deadline, async {
        let (_, stdout, stderr) = tokio::join!(
            async { status = Some(child.wait().await) },
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err),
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
mod tests {
    use super::*;

    #[tokio::test]
    async fn passes_and_stops_at_first_failure() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.txt"), "content").unwrap();
        let verifier = ShellVerifier::default();
        let ok = verifier
            .check(dir.path(), &["echo hello".into(), "git --version".into()])
            .await;
        assert!(all_passed(&ok), "{ok:?}");
        assert!(ok[0].output.contains("hello"));

        let bad = verifier
            .check(dir.path(), &["exit 3".into(), "echo never".into()])
            .await;
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].exit_code(), Some(3));
        assert!(!all_passed(&bad));
    }

    #[tokio::test]
    async fn checks_in_a_run_build_in_its_own_worktrees_target() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("worktrees");
        let dir = root.join("ab12cd34").join("integration");
        std::fs::create_dir_all(&dir).unwrap();
        // A non-Rust project declares the execution environment and resources explicitly.
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        let config = "[run.env]\nOUTPUT_DIR = \"{build}/assets\"\n[resources]\nbuild = { path = \"{build}/assets\" }\n";
        std::fs::write(dir.join("crossagents.toml"), config).unwrap();
        let verifier = ShellVerifier {
            worktrees: Some(root.clone()),
            ..ShellVerifier::default()
        };
        let echo = if cfg!(windows) {
            "echo %OUTPUT_DIR%"
        } else {
            "echo $OUTPUT_DIR"
        };
        let out = verifier.check(&dir, &[echo.into()]).await;
        let want = dunce::canonicalize(&root)
            .unwrap()
            .join("ab12cd34")
            .join("targets")
            .join("integration")
            .join("assets");
        assert_eq!(out[0].output, want.display().to_string());
        // A check holds the same build directory the agent builds into.
        let echo_resources = if cfg!(windows) {
            "echo %CROSSAGENTS_RESOURCES%"
        } else {
            "echo $CROSSAGENTS_RESOURCES"
        };
        let out = verifier.check(&dir, &[echo_resources.into()]).await;
        let resources: serde_json::Value = serde_json::from_str(&out[0].output).unwrap();
        assert_eq!(resources[0]["name"], "build");
        assert_eq!(resources[0]["access"], "exclusive");
        assert_eq!(resources[0]["path"], want.display().to_string());
        // A task's checkout builds in its own, not in the run's.
        let task = root.join("ab12cd34").join("auth");
        std::fs::create_dir_all(&task).unwrap();
        std::fs::write(task.join("crossagents.toml"), config).unwrap();
        let out = verifier.check(&task, &[echo.into()]).await;
        assert!(
            Path::new(&out[0].output).ends_with(Path::new("auth").join("assets")),
            "{}",
            out[0].output
        );
        assert_ne!(out[0].output, want.display().to_string());
    }

    #[tokio::test]
    async fn invalid_execution_configuration_cannot_silently_drop_resources() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("worktrees");
        let dir = root.join("run").join("task");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("crossagents.toml"),
            "[resources]\nassets = { path = \"{bad}/assets\" }\n",
        )
        .unwrap();
        let verifier = ShellVerifier {
            worktrees: Some(root),
            locks: Some(home.path().join("locks")),
            ..ShellVerifier::default()
        };
        let output = verifier.check(&dir, &["echo ran > ran.txt".into()]).await;
        assert!(!output[0].passed(), "{output:?}");
        assert!(matches!(
            output[0].outcome,
            exec::ExecutionOutcome::NotStarted {
                phase: exec::ExecutionPhase::Resolve,
                reason: exec::NotStartedReason::ResolutionFailure,
            }
        ));
        assert!(output[0].output.contains("crossagents.toml"));
        assert!(!dir.join("ran.txt").exists());
    }

    #[tokio::test]
    async fn timeout_fails() {
        let verifier = ShellVerifier {
            timeout: Duration::from_millis(200),
            max_output: 100,
            ..ShellVerifier::default()
        };
        let sleep = if cfg!(windows) {
            "ping -n 5 127.0.0.1"
        } else {
            "sleep 5"
        };
        let res = verifier.check(Path::new("."), &[sleep.into()]).await;
        assert!(!res[0].passed());
        assert!(matches!(
            res[0].outcome,
            exec::ExecutionOutcome::Started {
                completion: exec::Completion::TimedOut {
                    phase: exec::ExecutionPhase::Running
                },
                ..
            }
        ));
        assert!(res[0].output.contains("timed out"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_drain_timeout_retains_the_observed_root_exit() {
        let dir = tempfile::tempdir().unwrap();
        let verifier = ShellVerifier {
            timeout: Duration::from_millis(500),
            ..ShellVerifier::default()
        };
        let res = verifier
            .check(dir.path(), &["sleep 10 & exit 0".into()])
            .await;
        assert!(!res[0].passed(), "{res:?}");
        assert_eq!(res[0].exit_code(), Some(0));
        assert!(
            matches!(
                res[0].outcome,
                exec::ExecutionOutcome::Started {
                    completion: exec::Completion::TimedOut {
                        phase: exec::ExecutionPhase::Drain
                    },
                    ..
                }
            ),
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn a_timed_out_check_takes_what_it_started_along() {
        let dir = tempfile::tempdir().unwrap();
        let verifier = ShellVerifier {
            timeout: Duration::from_millis(500),
            ..ShellVerifier::default()
        };
        // The shell's child writes the file 3s in, long after the check gave up on it.
        let late = if cfg!(windows) {
            r#"powershell -NoProfile -Command "Start-Sleep 3; Set-Content -Path late.txt -Value x""#
        } else {
            "sh -c 'sleep 3; echo x > late.txt' & wait"
        };
        let res = verifier.check(dir.path(), &[late.into()]).await;
        assert!(res[0].output.contains("timed out"), "{res:?}");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            !dir.path().join("late.txt").exists(),
            "the check's child kept running"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn quoted_commands_reach_the_program_as_written() {
        let verifier = ShellVerifier::default();
        let exit = verifier
            .check(
                Path::new("."),
                &[r#"powershell -NoProfile -Command "exit 7""#.into()],
            )
            .await;
        assert_eq!(exit[0].exit_code(), Some(7), "{exit:?}");
        assert!(!exit[0].passed());

        let echo = verifier
            .check(Path::new("."), &[r#"echo "C:\Program Files\a b""#.into()])
            .await;
        assert_eq!(echo[0].output, r#""C:\Program Files\a b""#);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn plain_commands_still_work_on_windows() {
        let verifier = ShellVerifier::default();
        let out = verifier
            .check(
                Path::new("."),
                &[
                    "cargo --version".into(),
                    "echo one&& echo two".into(),
                    "echo piped | findstr piped".into(),
                ],
            )
            .await;
        assert!(all_passed(&out), "{out:?}");
        assert!(out[0].output.starts_with("cargo "));
        assert_eq!(out[1].output.lines().collect::<Vec<_>>(), ["one", "two"]);
        assert!(out[2].output.contains("piped"));
    }

    /// A long cargo run whose failing test printed early: the name and the panic message
    /// come first, the end of the output after them.
    #[test]
    fn a_failure_names_what_failed_before_the_end() {
        let mut text = String::from("running 3 tests\n");
        text.push_str("thread 'api::lands' panicked at crates/hub/tests/api.rs:12:5:\n");
        text.push_str("assertion `left == right` failed\n  left: 1\n right: 2\n");
        text.push_str("test api::lands ... FAILED\n");
        for i in 0..400 {
            text.push_str(&format!("test other::t{i} ... ok\n"));
        }
        text.push_str("test result: FAILED. 399 passed; 1 failed\n");
        text.push_str("error: test failed, to rerun pass `-p crossagents-hub --test api`");
        let out = failure_output(&text, 2_000);
        assert!(out.len() <= 2_200, "{}", out.len());
        let summary = out.split("\n\n").next().unwrap();
        assert!(
            summary.contains("panicked at crates/hub/tests/api.rs:12:5"),
            "{out}"
        );
        assert!(summary.contains("left: 1"), "{out}");
        assert!(summary.contains("api::lands ... FAILED"), "{out}");
        // The end is still there, and what it holds is not repeated in the summary.
        assert!(out.ends_with("--test api`"), "{out}");
        assert!(!summary.contains("to rerun pass"), "{out}");
        // Short output stays as it is; output that names nothing keeps its end.
        assert_eq!(failure_output("boom", 2_000), "boom");
        let quiet = "x\n".repeat(2_000);
        assert!(failure_output(&quiet, 100).starts_with("…(truncated)"));
    }

    #[test]
    fn tail_keeps_the_end() {
        let t = tail("abcdefghij", 4);
        assert!(t.ends_with("ghij"));
        assert_eq!(tail("abc", 4), "abc");
    }

    #[test]
    fn a_missing_program_is_named() {
        assert!(explain(Some(9009), String::new()).contains("can indicate"));
        assert!(explain(Some(127), String::new()).contains("not found"));
        assert_eq!(
            explain(Some(1), String::new()),
            "(the command printed nothing)"
        );
        assert_eq!(explain(Some(1), "boom".into()), "boom");
    }

    #[test]
    fn no_checks_is_not_a_pass() {
        assert!(!all_passed(&[]));
    }

    /// A run's worktree with explicit resources, the build
    /// directory a check there holds, and a verifier that holds it
    fn worktree(home: &tempfile::TempDir, tree: &str) -> (PathBuf, PathBuf, ShellVerifier) {
        let root = home.path().join("worktrees");
        let dir = root.join("ab12cd34").join(tree);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("crossagents.toml"),
            "[resources]\nbuild = { path = \"{build}/assets\" }\n",
        )
        .unwrap();
        let verifier = ShellVerifier {
            timeout: Duration::from_secs(30),
            worktrees: Some(root.clone()),
            locks: Some(home.path().join("locks")),
            ..ShellVerifier::default()
        };
        // The same path the check's commands get from their environment.
        let env = crate::workspace::worktree_run_env(&root, &dir)
            .unwrap()
            .unwrap();
        let build = PathBuf::from(&env.resources[0].path);
        assert_eq!(env.resources[0].name, "build");
        (dir, build, verifier)
    }

    /// Holds `path` the way `crossagents exec --resource build -- …` does.
    async fn hold(home: &tempfile::TempDir, path: &Path) -> exec::Held {
        let request = exec::Request::new(
            "cargo test --workspace",
            vec![exec::Resource::new("build", path, exec::Access::Exclusive)],
        );
        exec::acquire(&home.path().join("locks"), &request, |_| {})
            .await
            .expect("take the build directory")
    }

    #[tokio::test]
    async fn a_check_waits_for_a_build_another_executor_holds() {
        let home = tempfile::tempdir().unwrap();
        let (dir, build, verifier) = worktree(&home, "integration");
        std::fs::create_dir_all(&build).unwrap();
        let held = hold(&home, &build).await;

        let verifier_in_background = verifier.clone();
        let dir_in_background = dir.clone();
        let mut check = tokio::spawn(async move {
            verifier_in_background
                .check(&dir_in_background, &["echo ran > ran.txt".into()])
                .await
        });
        // Far longer than the command takes: had it not waited, it would be done.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), &mut check)
                .await
                .is_err(),
            "the check did not wait for the build directory"
        );
        assert!(!dir.join("ran.txt").exists());

        drop(held);
        let out = check.await.unwrap();
        assert!(out[0].passed(), "{out:?}");
        assert!(dir.join("ran.txt").exists(), "the check never ran");
    }

    #[tokio::test]
    async fn a_check_that_could_not_get_the_build_directory_says_who_held_it() {
        let home = tempfile::tempdir().unwrap();
        let (dir, build, verifier) = worktree(&home, "integration");
        std::fs::create_dir_all(&build).unwrap();
        let held = hold(&home, &build).await;

        let short = ShellVerifier {
            timeout: Duration::from_millis(300),
            ..verifier.clone()
        };
        let out = short.check(&dir, &["echo ran > ran.txt".into()]).await;
        assert!(!out[0].passed());
        assert_eq!(out[0].exit_code(), None, "{out:?}");
        assert_eq!(
            out[0].outcome,
            exec::ExecutionOutcome::NotStarted {
                phase: exec::ExecutionPhase::Acquire,
                reason: exec::NotStartedReason::LockTimeout,
            }
        );
        assert!(out[0].output.contains("waiting for build"), "{out:?}");
        assert!(out[0].output.contains("cargo test --workspace"), "{out:?}");
        assert!(out[0].output.contains("not a problem"), "{out:?}");
        assert!(!dir.join("ran.txt").exists(), "the check ran anyway");
        drop(held);

        let out = verifier
            .check(&dir, &["echo ran > ran.txt && exit 75".into()])
            .await;
        assert!(!out[0].passed());
        assert_eq!(out[0].exit_code(), Some(75));
        assert!(matches!(
            out[0].outcome,
            exec::ExecutionOutcome::Started {
                root: exec::RootExit::Exited { code: 75 },
                completion: exec::Completion::Finished,
                ..
            }
        ));
        assert!(dir.join("ran.txt").exists(), "the real child never ran");
    }

    #[tokio::test]
    async fn two_checks_in_one_checkout_take_turns() {
        let home = tempfile::tempdir().unwrap();
        let (dir, _build, verifier) = worktree(&home, "integration");
        // Each check writes its start and its end, so the log shows whether they overlapped.
        let command = if cfg!(windows) {
            r#"powershell -NoProfile -Command "Add-Content -Path log.txt -Value ('start ' + [DateTime]::UtcNow.Ticks); Start-Sleep -Milliseconds 300; Add-Content -Path log.txt -Value ('end ' + [DateTime]::UtcNow.Ticks)""#
        } else {
            "sh -c 'echo start $(date +%s%N) >> log.txt; sleep 0.3; echo end $(date +%s%N) >> log.txt'"
        };
        let (first, dir_one, command_one) = (verifier.clone(), dir.clone(), command.to_owned());
        let (second, dir_two, command_two) = (verifier.clone(), dir.clone(), command.to_owned());
        let (one, two) = tokio::join!(
            async move { first.check(&dir_one, &[command_one]).await },
            async move { second.check(&dir_two, &[command_two]).await },
        );
        assert!(one[0].passed(), "{one:?}");
        assert!(two[0].passed(), "{two:?}");

        let log = std::fs::read_to_string(dir.join("log.txt")).unwrap();
        let lines: Vec<&str> = log.lines().map(str::trim).collect();
        let phases: Vec<&str> = lines
            .iter()
            .map(|line| line.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(
            phases,
            ["start", "end", "start", "end"],
            "the checks overlapped: {log}"
        );
    }

    #[tokio::test]
    async fn a_check_group_holds_the_resource_across_its_commands() {
        let home = tempfile::tempdir().unwrap();
        let (dir, _build, verifier) = worktree(&home, "integration");
        let first = if cfg!(windows) {
            r#"echo first>log.txt && powershell -NoProfile -Command "Start-Sleep -Milliseconds 1200""#
        } else {
            "echo first > log.txt && sleep 1.2"
        };
        let group_verifier = verifier.clone();
        let group_dir = dir.clone();
        let group = tokio::spawn(async move {
            group_verifier
                .check(&group_dir, &[first.into(), "echo second >> log.txt".into()])
                .await
        });
        tokio::time::timeout(Duration::from_secs(15), async {
            while !dir.join("log.txt").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let contender = verifier
            .check(&dir, &["echo other >> log.txt".into()])
            .await;
        let group = group.await.unwrap();
        assert!(
            all_passed(&group) && all_passed(&contender),
            "{group:?} {contender:?}"
        );
        assert_ne!(group[0].execution_id, group[1].execution_id);
        let log = std::fs::read_to_string(dir.join("log.txt")).unwrap();
        assert_eq!(
            log.lines().map(str::trim).collect::<Vec<_>>(),
            ["first", "second", "other"]
        );
    }

    #[tokio::test]
    async fn another_worktree_s_build_directory_does_not_hold_a_check_up() {
        let home = tempfile::tempdir().unwrap();
        let (_one_dir, one_build, _one) = worktree(&home, "integration");
        let (two_dir, _two_build, two) = worktree(&home, "auth");
        std::fs::create_dir_all(&one_build).unwrap();
        let held = hold(&home, &one_build).await;

        let started = std::time::Instant::now();
        let out = two.check(&two_dir, &["echo ok".into()]).await;
        assert!(out[0].passed(), "{out:?}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "another worktree's lock held it up for {:?}",
            started.elapsed()
        );
        drop(held);
    }
}
