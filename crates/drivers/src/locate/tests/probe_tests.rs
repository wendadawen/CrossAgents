use std::time::{Duration, Instant, SystemTime};

use crossagents_core::CliStatus;

#[cfg(windows)]
use super::super::paths::windows_candidates;
use super::super::paths::{parse_reg_path, registry_dirs};
use super::super::probe::{VERSION_RETRY, VersionEntry, modified, parse_version};
use super::super::*;
use super::{machine, touch};

/// A stand-in CLI that answers `--version` with `version`.
#[cfg(windows)]
fn version_script(path: &Path, version: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("@echo off\r\necho {version}\r\n")).unwrap();
}

#[cfg(not(windows))]
fn version_script(path: &Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\necho {version}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A stand-in CLI that records each `--version` run in `runs`, then prints `version` (or
/// nothing, when `version` is empty).
#[cfg(windows)]
fn counting_script(path: &Path, runs: &Path, version: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let answer = if version.is_empty() {
        String::new()
    } else {
        format!("echo {version}\r\n")
    };
    std::fs::write(
        path,
        format!("@echo off\r\necho run>>\"{}\"\r\n{answer}", runs.display()),
    )
    .unwrap();
}

#[cfg(not(windows))]
fn counting_script(path: &Path, runs: &Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let answer = if version.is_empty() {
        String::new()
    } else {
        format!("echo {version}\n")
    };
    std::fs::write(
        path,
        format!("#!/bin/sh\necho run >> '{}'\n{answer}", runs.display()),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A stand-in CLI whose `--version` takes far longer than any timeout a test sets.
#[cfg(windows)]
fn slow_script(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        "@echo off\r\nping -n 30 127.0.0.1 >nul\r\necho 9.9.9\r\n",
    )
    .unwrap();
}

#[cfg(not(windows))]
fn slow_script(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\nsleep 30\necho 9.9.9\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// How many times a [`counting_script`] was run.
fn run_count(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// Reads the status until no probe is out, as a client polling `GET /v1/plugins` does.
async fn settled(cli: &Cli, machine: &Machine) -> CliStatus {
    for _ in 0..400 {
        let status = cli.status_in(machine).await;
        if !status.probing {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the version probe never ended");
}

fn set_modified(path: &Path, when: SystemTime) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(when))
        .unwrap();
}

/// The version is kept with the file it came from: a new modification time (the CLI was
/// updated in place) is asked again, an unchanged one is not.
#[tokio::test]
async fn the_version_is_asked_again_when_the_file_changes() {
    let dir = tempfile::tempdir().unwrap();
    let shim = dir.path().join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    version_script(&shim, "1.0.0");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());
    let installed_at = std::fs::metadata(&shim).unwrap().modified().unwrap();
    assert_eq!(cli.version_in(&machine).await.as_deref(), Some("1.0.0"));
    // Rewritten, but with the modification time it had: the answer still stands.
    version_script(&shim, "2.0.0");
    set_modified(&shim, installed_at);
    assert_eq!(cli.version_in(&machine).await.as_deref(), Some("1.0.0"));
    // Updated: a newer modification time, so it is asked again.
    set_modified(&shim, installed_at + Duration::from_secs(60));
    assert_eq!(cli.version_in(&machine).await.as_deref(), Some("2.0.0"));
}

#[test]
fn settings_can_be_given_per_system() {
    let locator: Locator = toml::from_str(
        r#"
        [bundled]
        windows = ["%LOCALAPPDATA%/OpenAI/Codex/bin/*/codex.exe"]
        macos = ["/Applications/Codex.app/Contents/Resources/codex"]
        "#,
    )
    .unwrap();
    assert!(locator.bundled.get_for("windows").is_some());
    assert!(locator.bundled.get_for("macos").is_some());
    assert_eq!(locator.bundled.get_for("linux"), None);
}

#[test]
fn the_missing_message_is_built_from_the_description() {
    let install: Install = toml::from_str(
        r#"
        label = "CodeBuddy"
        hint = "npm install -g @tencent-ai/codebuddy-code"
        login = "then sign in once with `codebuddy` and `/login` (or set CODEBUDDY_API_KEY)"
        notes = "The copy inside WorkBuddy cannot run outside the WorkBuddy app."
        "#,
    )
    .unwrap();
    assert_eq!(
        install
            .missing_message("codebuddy", &machine(Path::new("/no/such/dir")))
            .unwrap(),
        "the CodeBuddy CLI is not installed: run `npm install -g @tencent-ai/codebuddy-code`, \
         then sign in once with `codebuddy` and `/login` (or set CODEBUDDY_API_KEY). \
         The copy inside WorkBuddy cannot run outside the WorkBuddy app."
    );
    assert_eq!(
        Install::default().missing_message("codex", &Machine::default()),
        None
    );
}

#[test]
fn versions_are_read_from_what_the_cli_prints() {
    assert_eq!(
        parse_version("2.1.304 (Claude Code)").as_deref(),
        Some("2.1.304")
    );
    assert_eq!(
        parse_version("codex-cli 0.158.0\n").as_deref(),
        Some("0.158.0")
    );
    assert_eq!(parse_version("v1.2.3").as_deref(), Some("1.2.3"));
    assert_eq!(parse_version("1.2").as_deref(), Some("1.2"));
    assert_eq!(parse_version("no version here"), None);
    assert_eq!(parse_version(""), None);
    // What Cursor prints: a build id after a `-` is part of the version, not the end of it.
    assert_eq!(
        parse_version("2026.10.22-27dcf5f\n").as_deref(),
        Some("2026.10.22-27dcf5f")
    );
    // A prerelease may carry dots of its own, and a build may come after a `+`.
    assert_eq!(
        parse_version("1.2.3-beta.1").as_deref(),
        Some("1.2.3-beta.1")
    );
    assert_eq!(
        parse_version("v2.0.0-rc.1+build.7 shipped").as_deref(),
        Some("2.0.0-rc.1+build.7")
    );
    // No dot between numbers, no version: a range and a date are not versions.
    assert_eq!(parse_version("10-20"), None);
    assert_eq!(parse_version("2026-10-22"), None);
    assert_eq!(parse_version("1.-2"), None);
}

/// The first method this machine can use wins: its `os` has to match and everything it
/// `requires` has to be on `PATH`.
#[test]
fn the_first_usable_install_method_wins() {
    let dir = tempfile::tempdir().unwrap();
    let install: Install = toml::from_str(
        r#"
        [[methods]]
        id = "npm"
        requires = ["crossagents-no-such-tool"]
        run = ["npm", "install", "-g", "demo"]

        [[methods]]
        id = "native"
        run = ["demo-install"]
        "#,
    )
    .unwrap();
    let m = machine(dir.path());
    // The first needs something this machine does not have.
    assert_eq!(
        install.method_for(&m).map(|method| method.id.as_str()),
        Some("native")
    );

    // Nothing usable: the old hint still says what to copy.
    let mut only_missing: Install = toml::from_str(
        r#"
        [[methods]]
        id = "npm"
        requires = ["crossagents-no-such-tool"]
        run = ["npm", "install", "-g", "demo"]
        "#,
    )
    .unwrap();
    assert!(only_missing.method_for(&m).is_none());
    only_missing.hint = Some("npm install -g demo".into());
    assert_eq!(
        only_missing.hint_for(&m).as_deref(),
        Some("npm install -g demo")
    );
}

#[test]
fn a_method_for_another_system_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let other = if cfg!(windows) { "macos" } else { "windows" };
    let install: Install = toml::from_str(&format!(
        "[[methods]]\nid = \"native\"\nos = [\"{other}\"]\nrun = [\"demo-install\"]\n"
    ))
    .unwrap();
    assert!(install.method_for(&machine(dir.path())).is_none());
}

/// Where a file is says which method put it there: npm writes under `node_modules`,
/// the vendors' own installers beside the user's programs.
#[test]
fn only_what_a_method_installed_can_be_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let install: Install = toml::from_str(
        r#"
        [[methods]]
        id = "npm"
        run = ["npm", "install", "-g", "demo"]
        upgrade = ["npm", "install", "-g", "demo@latest"]

        [[methods]]
        id = "native"
        run = ["demo-install"]
        upgrade = ["demo", "update"]
        "#,
    )
    .unwrap();
    let m = machine(dir.path());
    let npm = dir.path().join("node_modules").join("@demo").join("cli");
    let native = dir.path().join(".local").join("bin").join("demo");

    assert_eq!(
        install.upgrade_for(CliSource::Path, &npm, &m),
        Some(vec![
            "npm".into(),
            "install".into(),
            "-g".into(),
            "demo@latest".into()
        ])
    );
    assert_eq!(
        install.upgrade_for(CliSource::Path, &native, &m),
        Some(vec!["demo".into(), "update".into()])
    );
    // A copy another app keeps is that app's to update; a configured program is the
    // person's. Neither is touched.
    assert_eq!(install.upgrade_for(CliSource::Bundled, &npm, &m), None);
    assert_eq!(install.upgrade_for(CliSource::Config, &npm, &m), None);
    assert_eq!(install.upgrade_for(CliSource::Env, &npm, &m), None);
}

/// A desktop app that updates brings a newer build while the old one stays: the copy is
/// scanned again every time, so the newest one is used without a restart.
#[test]
fn a_bundled_copy_is_scanned_again_every_time() {
    let dir = tempfile::tempdir().unwrap();
    let build = |app: &str| {
        dir.path()
            .join("Claude-Data")
            .join(app)
            .join("claude-code")
            .join("1.0.0")
            .join("build")
            .join("claude.exe")
    };
    let older = build("app-1.0.0");
    touch(&older);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        bundled = ["%LOCALAPPDATA%/Claude-Data/*/claude-code/*/*/claude.exe"]
        "#,
    )
    .unwrap();
    let m = Machine {
        path: Some(Vec::new()),
        vars: Some(BTreeMap::from([(
            "LOCALAPPDATA".to_owned(),
            dir.path().display().to_string(),
        )])),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(Vec::new()),
    };
    let cli = Cli::new(Vec::new(), locator, Install::default());
    assert_eq!(cli.found_in(&m).unwrap().path, older);
    // The old build is still there, but a newer one arrived.
    std::thread::sleep(Duration::from_millis(20));
    let newer = build("app-2.0.0");
    touch(&newer);
    assert_eq!(cli.found_in(&m).unwrap().path, newer);
}

/// A failed version probe is not remembered for good: a CLI that could not answer while
/// it was being installed is asked again a minute later.
#[test]
fn a_failed_version_probe_is_tried_again_after_a_minute() {
    let dir = tempfile::tempdir().unwrap();
    let shim = dir.path().join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    touch(&shim);
    let locator: Locator = toml::from_str(r#"commands = ["claude"]"#).unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let found = cli.found_in(&machine(dir.path())).unwrap();
    let modified = modified(&found.path).unwrap();

    let fail_at = |when: Instant| VersionEntry {
        path: found.path.clone(),
        modified: Some(modified),
        value: None,
        failed_at: Some(when),
    };
    cli.cache().version = Some(fail_at(Instant::now()));
    assert_eq!(cli.known_version(&found), Some(None), "asked, no answer");
    cli.cache().version = Some(fail_at(
        Instant::now() - VERSION_RETRY - Duration::from_secs(1),
    ));
    assert_eq!(cli.known_version(&found), None, "time to ask again");
    // A success is kept with the file it came from.
    cli.cache().version = Some(VersionEntry {
        path: found.path.clone(),
        modified: Some(modified),
        value: Some("1.2.3".into()),
        failed_at: None,
    });
    assert_eq!(cli.known_version(&found), Some(Some("1.2.3".into())));
    // A file whose modification time cannot be read is keyed by its path alone; one read
    // now is a different key, so it is asked again rather than answered from the cache.
    cli.cache().version = Some(VersionEntry {
        path: found.path.clone(),
        modified: None,
        value: None,
        failed_at: Some(Instant::now()),
    });
    assert_eq!(cli.known_version(&found), None, "a different key: ask");
}

/// The registry's `PATH` is merged with the process's: a CLI installed while the hub
/// runs lands in a directory the hub's own `PATH` never had.
#[test]
fn the_lookup_sees_the_registry_path_too() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    let cli = fresh.join(if cfg!(windows) { "demo.exe" } else { "demo" });
    touch(&cli);
    let locator: Locator = toml::from_str(r#"commands = ["demo"]"#).unwrap();
    let m = Machine {
        path: Some(vec![dir.path().join("empty")]),
        vars: Some(BTreeMap::new()),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(vec![fresh]),
    };
    assert_eq!(locator.locate_in(&m).unwrap().path, cli);
}

#[test]
fn the_registry_path_is_merged_and_expanded() {
    let vars = BTreeMap::from([("USERPROFILE".to_owned(), r"C:\Users\me".to_owned())]);
    let lookup = |name: &str| vars.get(name).cloned();
    let dirs = registry_dirs(
        Some(r"C:\one;%USERPROFILE%\bin;C:\one"),
        Some(r"C:\two;%NOT_SET%\x"),
        &lookup,
    );
    let names: Vec<String> = dirs.iter().map(|dir| dir.display().to_string()).collect();
    // User first, then machine; repeats dropped; an unset name contributes nothing.
    assert_eq!(names.len(), 4, "{names:?}");
    assert_eq!(names[0], r"C:\one");
    assert_eq!(names[1], r"C:\Users\me\bin");
    assert_eq!(names[2], r"C:\two");
    assert_eq!(names[3], r"\x");
}

#[test]
fn a_registry_value_is_read_from_reg_query_output() {
    let out = "\r\nHKEY_CURRENT_USER\\Environment\r\n    \
               Path    REG_EXPAND_SZ    %USERPROFILE%\\bin;C:\\tools\r\n\r\n";
    assert_eq!(
        parse_reg_path(out).as_deref(),
        Some("%USERPROFILE%\\bin;C:\\tools")
    );
    assert_eq!(parse_reg_path("no value here"), None);
}

/// Windows names an entry point by extension, and never by `.ps1`: Cursor's agent puts
/// `agent.ps1` beside `agent.cmd`, and the execution policy refuses the script
#[cfg(windows)]
#[test]
fn windows_names_an_entry_point_by_its_extensions() {
    let bare = PathBuf::from(r"C:\Users\me\.local\bin\agent");
    assert_eq!(
        windows_candidates(bare.clone()),
        vec![
            PathBuf::from(r"C:\Users\me\.local\bin\agent.exe"),
            PathBuf::from(r"C:\Users\me\.local\bin\agent.cmd"),
            PathBuf::from(r"C:\Users\me\.local\bin\agent.bat"),
            bare,
        ]
    );
    // A script is dropped, whatever case its extension is written in.
    assert!(windows_candidates(PathBuf::from(r"C:\bin\agent.ps1")).is_empty());
    assert!(windows_candidates(PathBuf::from(r"C:\bin\agent.PS1")).is_empty());
    assert_eq!(
        windows_candidates(PathBuf::from(r"C:\bin\agent.CMD")),
        vec![PathBuf::from(r"C:\bin\agent.CMD")]
    );
}

/// One `paths` entry names the batch wrapper when that is all there is, and names
/// nothing when the only file left is the PowerShell script beside it.
#[cfg(windows)]
#[test]
fn a_batch_entry_point_is_found_and_a_powershell_script_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    touch(&bin.join("agent.ps1"));
    touch(&bin.join("agent.cmd"));
    let locator: Locator = toml::from_str(r#"paths = ["~/bin/agent"]"#).unwrap();
    let found = locator.locate_in(&machine(dir.path())).unwrap();
    assert_eq!(found.path, bin.join("agent.cmd"));

    std::fs::remove_file(bin.join("agent.cmd")).unwrap();
    assert!(
        locator.locate_in(&machine(dir.path())).is_none(),
        "agent.ps1 must never be run as the CLI"
    );
}

/// On `PATH`, the batch wrapper is picked over the script beside it.
#[cfg(windows)]
#[test]
fn path_lookup_skips_the_powershell_script() {
    let dir = tempfile::tempdir().unwrap();
    touch(&dir.path().join("agent.ps1"));
    touch(&dir.path().join("agent.cmd"));
    let locator: Locator = toml::from_str(r#"commands = ["agent"]"#).unwrap();
    let found = locator.locate_in(&machine(dir.path())).unwrap();
    assert_eq!(found.path, dir.path().join("agent.cmd"));

    std::fs::remove_file(dir.path().join("agent.cmd")).unwrap();
    assert!(locator.locate_in(&machine(dir.path())).is_none());
}

/// A status says a version probe is out while it is, so a client shows "asking" rather
/// than "unknown"; once the answer is in, it says no.
#[tokio::test]
async fn status_says_a_version_probe_is_running_until_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    version_script(&program, "1.0.0");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());

    let status = cli.status_in(&machine).await;
    assert!(status.located.as_ref().unwrap().version.is_none());
    assert!(
        status.probing,
        "the version was just asked for in the background"
    );
    assert_eq!(cli.version_in(&machine).await.as_deref(), Some("1.0.0"));
    // The probe the status started is still out for a moment; it ends on its own.
    let status = settled(&cli, &machine).await;
    assert_eq!(
        status.located.unwrap().version.as_deref(),
        Some("1.0.0"),
        "the answer the probe found is what the row shows"
    );
}

/// A probe that came back without a version is done asking: the client says "unknown",
/// not "asking" for ever.
#[tokio::test]
async fn a_probe_that_answered_nothing_stops_asking() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    version_script(&program, "no version here");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());

    assert_eq!(cli.version_in(&machine).await, None);
    let status = cli.status_in(&machine).await;
    assert!(status.located.is_some());
    assert!(!status.probing);
}

/// The version the bug started with: Cursor's build id is part of the version, and it is
/// reported rather than read as "no version".
#[tokio::test]
async fn a_version_with_a_build_suffix_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    version_script(&program, "2026.10.22-27dcf5f");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());

    let status = settled(&cli, &machine).await;
    assert_eq!(
        status.located.unwrap().version.as_deref(),
        Some("2026.10.22-27dcf5f")
    );
    assert!(!cli.status_in(&machine).await.probing);
}

/// A probe that has to be killed is still a probe that ended: the status stops saying one
/// is out, and no answer is kept.
#[tokio::test]
async fn a_probe_that_times_out_stops_saying_it_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    slow_script(&program);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default())
        .with_version_timeout(Duration::from_millis(300));
    let machine = machine(dir.path());

    assert!(
        cli.status_in(&machine).await.probing,
        "the probe was just started"
    );
    let status = settled(&cli, &machine).await;
    assert!(!status.probing, "a timed out probe is over");
    assert_eq!(status.located.unwrap().version, None);
    // And it is not asked again at once: the failure is remembered like any other.
    assert!(!cli.status_in(&machine).await.probing);
}

/// A failed probe is remembered for a minute: the status reads a client makes meanwhile
/// ask nothing. An explicit refresh forgets the failure and asks again.
#[tokio::test]
async fn a_failed_probe_is_not_asked_again_until_the_retry_window_passes() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("runs.txt");
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    counting_script(&program, &log, "");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());

    assert!(cli.status_in(&machine).await.probing);
    assert!(!settled(&cli, &machine).await.probing);
    assert_eq!(run_count(&log), 1, "asked once");
    // What the GUI's poll does: read the status again and again.
    for _ in 0..3 {
        assert!(!cli.status_in(&machine).await.probing);
    }
    assert_eq!(
        run_count(&log),
        1,
        "nothing was asked again within the window"
    );
    // The person clicks "detect again": the failure is forgotten and the CLI is asked.
    cli.forget();
    assert!(cli.status_in(&machine).await.probing);
    assert!(!settled(&cli, &machine).await.probing);
    assert_eq!(run_count(&log), 2, "an explicit refresh asks again");
}

/// A probe forgotten while it ran must not clear the flag of the probe that replaced it:
/// doing so made a status read start yet another probe, so "probing" was almost always
/// true.
#[test]
fn a_forgotten_probe_does_not_clear_the_newer_flag() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    touch(&program);
    let locator: Locator = toml::from_str(r#"commands = ["agent"]"#).unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());
    let found = cli.found_in(&machine).unwrap();

    let old = cli.mark_probing(&found).expect("the first probe claimed");
    cli.forget();
    let new = cli.mark_probing(&found).expect("the second probe claimed");
    assert_ne!(old, new);
    cli.release(old);
    assert!(cli.probing(&found), "the newer probe is still out");
    cli.release(new);
    assert!(!cli.probing(&found));
}

#[tokio::test]
async fn concurrent_version_reads_run_a_single_probe() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("runs.txt");
    let program = dir
        .path()
        .join(if cfg!(windows) { "agent.cmd" } else { "agent" });
    counting_script(&program, &log, "1.2.3");
    let locator: Locator = toml::from_str(
        r#"
        commands = ["agent"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());

    assert!(cli.status_in(&machine).await.probing);
    let (a, b) = tokio::join!(cli.version_in(&machine), cli.version_in(&machine));
    assert_eq!(a.as_deref(), Some("1.2.3"));
    assert_eq!(b.as_deref(), Some("1.2.3"));
    assert_eq!(run_count(&log), 1, "must not spawn duplicate --version probes");
}
