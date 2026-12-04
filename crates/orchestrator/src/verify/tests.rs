use super::*;

#[tokio::test]
async fn missing_output_pipe_records_output_failure() {
    let mut command = shell("exit 0");
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let (child, tree) = process::spawn_tree_observed(&mut command).unwrap();
    let (outcome, output) = observe_command(child, tree, Duration::from_secs(10), 1024).await;
    assert!(
        matches!(
            outcome,
            exec::ExecutionOutcome::Started {
                root: exec::RootExit::Exited { code: 0 },
                completion: exec::Completion::Unknown {
                    phase: exec::ExecutionPhase::Drain,
                    reason: exec::UnknownReason::OutputFailure,
                },
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!outcome.passed());
    assert!(output.contains("check stdout is not piped"), "{output}");
}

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
