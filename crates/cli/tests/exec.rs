//! `crossagents exec` end to end: two runners, the timeout, nesting and a forged
//! `CROSSAGENTS_HELD`.
//!
//! Every test name starts with `exec_`, so `cargo test -p crossagents-cli exec` runs them.
//! No hub is involved: the command has to work with the hub stopped.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use assert_cmd::Command as AssertCommand;
use crossagents_core::exec::{
    Completion, EXECUTABLE_ENV, ExecutionOutcome, ExecutionPhase, ExecutionReceipt, Executor,
    NotStartedReason, RESOURCES_ENV, RootExit, TreeDisposition, lock_path,
};

const BIN: &str = env!("CARGO_BIN_EXE_crossagents");

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary home");
        std::fs::write(dir.path().join("config.toml"), "[hub]\nport = 0\n").expect("write config");
        Self(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    /// The `build` directory of this home, created.
    fn build(&self) -> PathBuf {
        let path = self.path().join("build");
        std::fs::create_dir_all(&path).expect("create the build directory");
        path
    }

    fn exec(&self) -> AssertCommand {
        let mut command = AssertCommand::new(BIN);
        isolate_assert(&mut command, self.path());
        command
    }
}

/// Keeps a test from reaching the real home or an enclosing `exec`.
fn isolate(command: &mut Command, home: &Path) {
    command.env("CROSSAGENTS_HOME", home);
    command.env_remove("CROSSAGENTS_HUB_HOME");
    command.env_remove("CROSSAGENTS_HELD");
    command.env_remove("CROSSAGENTS_RESOURCES");
}

fn isolate_assert(command: &mut AssertCommand, home: &Path) {
    command.env("CROSSAGENTS_HOME", home);
    command.env_remove("CROSSAGENTS_HUB_HOME");
    command.env_remove("CROSSAGENTS_HELD");
    command.env_remove("CROSSAGENTS_RESOURCES");
}

/// A background `exec`, killed when the test ends.
struct Running(Child);

impl Running {
    fn spawn(home: &Path, args: &[String]) -> Self {
        let mut command = Command::new(BIN);
        isolate(&mut command, home);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Self(command.spawn().expect("start the first exec"))
    }

    fn wait(&mut self) -> std::process::ExitStatus {
        self.0.wait().expect("the first exec ends")
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn exec_args(resources: &[String], timeout: &str, command: &[String]) -> Vec<String> {
    let mut args = vec!["exec".to_owned()];
    for resource in resources {
        args.push("--resource".to_owned());
        args.push(resource.clone());
    }
    args.push("--timeout".to_owned());
    args.push(timeout.to_owned());
    args.push("--".to_owned());
    args.extend(command.iter().cloned());
    args
}

/// A command that uses the machine for a while without touching anything.
fn sleeper(seconds: u64) -> Vec<String> {
    #[cfg(windows)]
    {
        vec![
            "cmd".to_owned(),
            "/c".to_owned(),
            format!("ping -n {} 127.0.0.1 >NUL", seconds + 1),
        ]
    }
    #[cfg(not(windows))]
    {
        vec!["sh".to_owned(), "-c".to_owned(), format!("sleep {seconds}")]
    }
}

/// A command that ends with `code`.
fn exiting(code: i32) -> Vec<String> {
    #[cfg(windows)]
    {
        vec!["cmd".to_owned(), "/c".to_owned(), format!("exit {code}")]
    }
    #[cfg(not(windows))]
    {
        vec!["sh".to_owned(), "-c".to_owned(), format!("exit {code}")]
    }
}

/// Waits until a lock is taken *and* its record names a root process: the point at which the
/// second runner has something to wait for.
fn wait_until_held(home: &Path) {
    let locks = home.join("locks");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(entries) = std::fs::read_dir(&locks) {
            for entry in entries.flatten() {
                if !entry.file_name().to_string_lossy().ends_with(".holders") {
                    continue;
                }
                let Ok(records) = std::fs::read_dir(entry.path()) else {
                    continue;
                };
                for record in records.flatten() {
                    if let Ok(text) = std::fs::read_to_string(record.path())
                        && text.contains("\"root_pid\"")
                    {
                        return;
                    }
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "the first exec never took the lock in {}",
            locks.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The only lock file's name, `<hash>.lock`.
fn lock_file_name(home: &Path) -> String {
    let entries = std::fs::read_dir(home.join("locks")).expect("list the locks");
    entries
        .flatten()
        .find_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.ends_with(".lock").then_some(name)
        })
        .expect("a lock file")
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

// --- §7 item 5: the second runner waits, says so, and then runs -----------------------------

#[test]
fn exec_second_runner_waits_its_turn() {
    let home = Home::new();
    let build = home.build();
    let resource = format!("build={}", build.display());
    let mut first = Running::spawn(
        home.path(),
        &exec_args(std::slice::from_ref(&resource), "60s", &sleeper(4)),
    );
    wait_until_held(home.path());

    let started = Instant::now();
    let output = home
        .exec()
        .args(exec_args(&[resource], "60s", &exiting(0)))
        .assert()
        .success()
        .get_output()
        .clone();
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(1),
        "the second exec ran while the first held the resource: {waited:?}"
    );
    let reported = stderr(&output);
    assert!(
        reported.contains("waiting for build"),
        "the second exec did not say what it was waiting for: {reported}"
    );
    assert!(
        first.wait().success(),
        "the first exec should have finished normally"
    );
}

// --- §7 item 5: a short timeout is 75, not the command's failure ----------------------------

#[test]
fn exec_timeout_exits_with_75() {
    let home = Home::new();
    let build = home.build();
    let resource = format!("build={}", build.display());
    let _first = Running::spawn(
        home.path(),
        &exec_args(std::slice::from_ref(&resource), "60s", &sleeper(6)),
    );
    wait_until_held(home.path());

    let receipt = home.path().join("lock-timeout.json");
    #[cfg(windows)]
    let command = ["cmd", "/c", "echo started>lock-timeout-marker"];
    #[cfg(not(windows))]
    let command = ["sh", "-c", "printf started > lock-timeout-marker"];
    let command = command.map(str::to_owned);
    let mut args = exec_args(&[resource], "400ms", &command);
    args.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    let started = Instant::now();
    let output = home
        .exec()
        .current_dir(home.path())
        .args(args)
        .assert()
        .code(75)
        .get_output()
        .clone();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the timeout did not end the wait: {:?}",
        started.elapsed()
    );
    let reported = stderr(&output);
    assert!(reported.contains("timed out"), "{reported}");
    assert!(reported.contains("waiting for build"), "{reported}");
    assert!(!home.path().join("lock-timeout-marker").exists());
    assert_eq!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::NotStarted {
            phase: ExecutionPhase::Acquire,
            reason: NotStartedReason::LockTimeout,
        }
    );
}

#[test]
fn exec_nested_through_npm_and_node_does_not_wait_for_itself() {
    let home = Home::new();
    let assets = home.path().join("assets");
    let resource = format!("assets={}", assets.display());
    std::fs::write(
        home.path().join("package.json"),
        r#"{"scripts":{"test":"node nested.cjs"}}"#,
    )
    .unwrap();
    let receipt = home.path().join("nested.json");
    let mut inner = exec_args(
        std::slice::from_ref(&resource),
        "500ms",
        &[
            "node".into(),
            "-e".into(),
            "console.log('nested success')".into(),
        ],
    );
    inner.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    let script = format!(
        "const p = require('node:child_process').spawnSync({}, {}, {{stdio: 'inherit'}}); process.exit(p.status ?? 1);",
        serde_json::to_string(BIN).unwrap(),
        serde_json::to_string(&inner).unwrap()
    );
    std::fs::write(home.path().join("nested.cjs"), script).unwrap();
    let command = if cfg!(windows) {
        vec!["cmd".into(), "/c".into(), "npm test".into()]
    } else {
        vec!["npm".into(), "test".into()]
    };
    let output = home
        .exec()
        .current_dir(home.path())
        .args(exec_args(&[resource], "5s", &command))
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(String::from_utf8_lossy(&output.stdout).contains("nested success"));
    assert!(matches!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::Started {
            pid: Some(_),
            root: RootExit::Exited { code: 0 },
            tree: TreeDisposition::Inherited,
            completion: Completion::Finished,
        }
    ));
}

// --- §7 item 3: shared outside, exclusive inside: an error, not a wait ----------------------

#[test]
fn exec_nested_exclusive_after_shared_fails_at_once() {
    let home = Home::new();
    let build = home.build();
    let receipt = home.path().join("nesting-error.json");
    let mut inner = exec_args(&[format!("build={}", build.display())], "10s", &sleeper(10));
    inner.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    let mut nested = vec![BIN.to_owned()];
    nested.extend(inner);
    let outer = exec_args(
        &[format!("build={}:shared", build.display())],
        "60s",
        &nested,
    );

    let started = Instant::now();
    let output = home
        .exec()
        .args(outer)
        .assert()
        .failure()
        .get_output()
        .clone();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the inner exec waited instead of reporting the upgrade: {:?}",
        started.elapsed()
    );
    let reported = stderr(&output);
    assert!(
        reported.contains("cannot be upgraded"),
        "the stderr should explain the upgrade: {reported}"
    );
    assert_eq!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::NotStarted {
            phase: ExecutionPhase::Acquire,
            reason: NotStartedReason::Nesting,
        }
    );
}

// --- §7 item 8: a forged CROSSAGENTS_HELD does not skip the lock -----------------------------

#[test]
fn exec_forged_held_environment_does_not_skip_locking() {
    let home = Home::new();
    let build = home.build();
    let resource = format!("build={}", build.display());
    let _first = Running::spawn(
        home.path(),
        &exec_args(std::slice::from_ref(&resource), "60s", &sleeper(6)),
    );
    wait_until_held(home.path());

    let name = lock_file_name(home.path());
    let hash = name.strip_suffix(".lock").unwrap();
    let records = home.path().join("locks").join(format!("{hash}.holders"));
    let record = std::fs::read_dir(records)
        .unwrap()
        .flatten()
        .find(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let holder: serde_json::Value =
        serde_json::from_slice(&std::fs::read(record.path()).unwrap()).unwrap();
    let live = format!("{};{hash}", holder["exec_id"].as_str().unwrap());
    let forged = format!("11111111111111111111111111111111;{hash}");
    for value in [forged, live] {
        // Even copying a genuine context cannot admit an unrelated process to the lock.
        let output = home
            .exec()
            .env("CROSSAGENTS_HELD", value)
            .args(exec_args(
                std::slice::from_ref(&resource),
                "400ms",
                &exiting(0),
            ))
            .assert()
            .code(75)
            .get_output()
            .clone();
        assert!(stderr(&output).contains("timed out"));
    }
}

// --- resources: CROSSAGENTS_RESOURCES and --resource NAME=PATH -------------------------------

#[test]
fn exec_reads_resources_from_the_environment() {
    let home = Home::new();
    let build = home.build();
    let declared = serde_json::json!([{
        "name": "build",
        "path": build.display().to_string(),
        "access": "shared",
    }])
    .to_string();

    home.exec()
        .env("CROSSAGENTS_RESOURCES", declared)
        .args(exec_args(&["build".to_owned()], "10s", &exiting(0)))
        .assert()
        .success();
}

#[test]
fn exec_project_contract_uses_absolute_argv_and_the_declared_locks() {
    let home = Home::new();
    let install = home.path().join("CrossAgents App");
    std::fs::create_dir(&install).unwrap();
    let exe = install.join(format!("crossagents{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(BIN, &exe).unwrap();
    let executor = Executor::new(&exe).unwrap();
    let prefix = executor.project_argv();
    let assets = home.path().join("asset output");
    let cache = home.path().join("cache output");
    // The Hub resolves existing checkout directories before filling resource paths.
    // Keep the output directories absent and declare them through the canonical parent.
    let canonical_home = std::fs::canonicalize(home.path()).unwrap();
    let declared = serde_json::json!([
        {"name": "assets", "path": canonical_home.join("asset output"), "access": "exclusive"},
        {"name": "cache", "path": canonical_home.join("cache output"), "access": "shared"},
    ]);
    let run = |resources: &str| {
        let mut command = Command::new(prefix[0]);
        isolate(&mut command, home.path());
        command
            .current_dir(home.path())
            .env("PATH", "")
            .env("CROSSAGENTS_HUB_HOME", home.path())
            .env(EXECUTABLE_ENV, executor.program())
            .env(RESOURCES_ENV, resources)
            .args(&prefix[1..])
            // The child executable itself has spaces in its filename's directory.
            .arg(&exe)
            .arg("--version");
        let out = command.output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(String::from_utf8_lossy(&out.stdout).contains("crossagents"));
    };
    // A stripped environment must never silently turn a resource-bearing contract into
    // an unlocked command. Only an explicit empty declaration means no locks.
    let mut missing = AssertCommand::new(&exe);
    isolate_assert(&mut missing, home.path());
    let missing_output = missing
        .args(&prefix[1..])
        .arg(&exe)
        .arg("--version")
        .assert()
        .failure()
        .get_output()
        .clone();
    assert!(stderr(&missing_output).contains(RESOURCES_ENV));
    assert!(missing_output.stdout.is_empty());
    run("[]");
    let locks = home.path().join("locks");
    assert!(!lock_path(&locks, &assets).exists());
    assert!(!lock_path(&locks, &cache).exists());
    run(&declared.to_string());
    assert!(lock_path(&locks, &assets).exists());
    assert!(lock_path(&locks, &cache).exists());

    // Shell-only tools must choose the syntax of the actual shell. Both paths below
    // invoke the same absolute executable with a PATH that cannot resolve its name.
    let switches = prefix[1..].join(" ");
    #[cfg(unix)]
    let mut shell = {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!(
            "\"${EXECUTABLE_ENV}\" {switches} \"${EXECUTABLE_ENV}\" --version"
        ));
        command
    };
    #[cfg(windows)]
    let mut shell = {
        let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let mut command = Command::new(root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "& $env:{EXECUTABLE_ENV} {switches} $env:{EXECUTABLE_ENV} --version; exit $LASTEXITCODE"
            ));
        command
    };
    isolate(&mut shell, home.path());
    let out = shell
        .env("PATH", "")
        .env(EXECUTABLE_ENV, executor.program())
        .env(RESOURCES_ENV, declared.to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("crossagents"));

    // The supplied argv competes for the same lock as an explicitly named resource
    // even through the original spelling of the home directory.
    let _first = Running::spawn(
        home.path(),
        &exec_args(
            &[format!("different-name={}", assets.display())],
            "60s",
            &sleeper(6),
        ),
    );
    wait_until_held(home.path());
    let mut command = AssertCommand::new(&exe);
    isolate_assert(&mut command, home.path());
    command
        .env("PATH", "")
        .env(RESOURCES_ENV, declared.to_string())
        .args(["exec", "--all-resources", "--timeout", "400ms", "--"])
        .arg(&exe)
        .arg("--version")
        .assert()
        .code(75);
}

#[test]
fn exec_reports_a_resource_it_cannot_find() {
    let home = Home::new();
    let receipt = home.path().join("invalid-resource.json");
    let mut args = exec_args(&["nope".to_owned()], "10s", &exiting(0));
    args.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    let output = home
        .exec()
        .args(args)
        .assert()
        .failure()
        .get_output()
        .clone();
    let reported = stderr(&output);
    assert!(reported.contains("not declared"), "{reported}");
    assert_eq!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::NotStarted {
            phase: ExecutionPhase::Resolve,
            reason: NotStartedReason::InvalidRequest,
        }
    );
}

// --- the command's own exit code passes through ---------------------------------------------

#[test]
fn exec_passes_the_command_exit_code() {
    let home = Home::new();
    home.exec()
        .args(exec_args(&[], "10s", &exiting(7)))
        .assert()
        .code(7);
}

fn read_receipt(path: &Path) -> ExecutionReceipt {
    serde_json::from_slice(&std::fs::read(path).expect("execution receipt")).expect("typed receipt")
}

#[test]
fn exec_receipt_distinguishes_child_75_and_preserves_streams() {
    let home = Home::new();
    let receipt = home.path().join("child.json");
    let mut command = exiting(75);
    #[cfg(windows)]
    {
        command[2] = "echo child-out& echo child-error 1>&2& exit 75".to_owned();
    }
    #[cfg(not(windows))]
    {
        command[2] = "echo child-out; echo child-error >&2; exit 75".to_owned();
    }
    let mut args = exec_args(&[], "10s", &command);
    args.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    let output = home
        .exec()
        .args(args)
        .assert()
        .code(75)
        .get_output()
        .clone();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "child-out");
    assert_eq!(stderr(&output).trim(), "child-error");
    let raw = std::fs::read_to_string(&receipt).unwrap();
    assert!(!raw.contains("child-out") && !raw.contains("child-error"));
    assert!(matches!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::Started {
            pid: Some(_),
            root: RootExit::Exited { code: 75 },
            tree: TreeDisposition::Empty,
            completion: Completion::Finished,
        }
    ));
}

#[test]
fn exec_receipt_records_missing_program() {
    let home = Home::new();
    let receipt = home.path().join("missing.json");
    let program = home.path().join("does-not-exist");
    let mut args = exec_args(&[], "10s", &[program.display().to_string()]);
    args.splice(
        1..1,
        ["--receipt".to_owned(), receipt.display().to_string()],
    );
    home.exec().args(args).assert().code(1);
    assert_eq!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::NotStarted {
            phase: ExecutionPhase::Spawn,
            reason: NotStartedReason::MissingProgram,
        }
    );
}

#[cfg(unix)]
#[test]
fn exec_receipt_preserves_signal_and_shell_exit_mapping() {
    let home = Home::new();
    let receipt = home.path().join("signal.json");
    home.exec()
        .args(["exec", "--receipt"])
        .arg(&receipt)
        .args(["--", "sh", "-c", "kill -TERM $$"])
        .assert()
        .code(1);
    assert!(matches!(
        read_receipt(&receipt).outcome,
        ExecutionOutcome::Started {
            pid: Some(_),
            root: RootExit::Signalled { signal: 15 },
            tree: TreeDisposition::Empty,
            completion: Completion::Finished,
        }
    ));
}
