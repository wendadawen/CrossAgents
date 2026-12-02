mod probe_tests;

use std::time::Duration;

use super::paths::{batch_exe, display};
use super::*;

pub(super) fn machine(dir: &Path) -> Machine {
    Machine {
        path: Some(vec![dir.to_path_buf()]),
        vars: Some(BTreeMap::new()),
        home: Some(dir.to_path_buf()),
        // The real registry is never read in a test.
        registry_path: Some(Vec::new()),
    }
}

pub(super) fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
}

#[test]
fn a_command_on_path_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let shim = if cfg!(windows) {
        dir.path().join("claude.cmd")
    } else {
        dir.path().join("claude")
    };
    touch(&shim);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        paths = ["~/.local/bin/claude"]
        "#,
    )
    .unwrap();
    let found = locator.locate_in(&machine(dir.path())).unwrap();
    assert_eq!(found.source, CliSource::Path);
    assert_eq!(found.path, shim);
    assert_eq!(found.argv, [display(&shim)]);
}

#[test]
fn the_vendors_native_install_comes_after_path() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join(".local")
        .join("bin")
        .join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
    touch(&exe);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        paths = ["~/.local/bin/claude"]
        "#,
    )
    .unwrap();
    // Not on PATH: the vendor's own install is next.
    let machine = Machine {
        path: Some(vec![dir.path().join("empty")]),
        vars: Some(BTreeMap::new()),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(Vec::new()),
    };
    let found = locator.locate_in(&machine).unwrap();
    assert_eq!(found.source, CliSource::Native);
    assert_eq!(found.path, exe);
}

#[test]
fn the_newest_bundled_copy_wins() {
    let dir = tempfile::tempdir().unwrap();
    let older = dir
        .path()
        .join("Claude-Data")
        .join("app")
        .join("claude-code");
    let older = older.join("1.0.0").join("build");
    let newer = dir
        .path()
        .join("Claude-Data")
        .join("app2")
        .join("claude-code");
    let newer = newer.join("2.0.0").join("build");
    touch(&older.join("claude.exe"));
    std::thread::sleep(Duration::from_millis(20));
    touch(&newer.join("claude.exe"));
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        bundled = ["%LOCALAPPDATA%/Claude-Data/*/claude-code/*/*/claude.exe"]
        "#,
    )
    .unwrap();
    let machine = Machine {
        path: Some(Vec::new()),
        vars: Some(BTreeMap::from([(
            "LOCALAPPDATA".to_owned(),
            dir.path().display().to_string(),
        )])),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(Vec::new()),
    };
    let found = locator.locate_in(&machine).unwrap();
    assert_eq!(found.source, CliSource::Bundled);
    assert_eq!(found.path, newer.join("claude.exe"));
}

#[test]
fn a_batch_wrapper_is_replaced_by_the_exe_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("app").join("with-cli.exe");
    touch(&real);
    let wrapper = dir.path().join("with-cli.cmd");
    std::fs::write(
        &wrapper,
        format!(
            "@echo off\r\n\"{}\" %*\r\nexit /b %errorlevel%\r\n",
            real.display()
        ),
    )
    .unwrap();
    let relative = dir.path().join("rel.cmd");
    std::fs::write(
        &relative,
        "@ECHO off\r\n\"%~dp0\\app\\with-cli.exe\" %*\r\n",
    )
    .unwrap();
    let script = dir.path().join("script.cmd");
    std::fs::write(&script, "@echo off\r\nnode \"%~dp0\\cli.js\" %*\r\n").unwrap();

    assert_eq!(batch_exe(&wrapper), Some(real.clone()));
    assert_eq!(
        batch_exe(&relative),
        Some(dir.path().join("app").join("with-cli.exe"))
    );
    assert_eq!(batch_exe(&script), None);
    assert_eq!(batch_exe(&real), None);
    assert_eq!(batch_exe(&dir.path().join("missing.cmd")), None);

    if cfg!(windows) {
        let locator: Locator = toml::from_str(
            r#"
            commands = ["with-cli"]
            shim = "batch-exe"
            "#,
        )
        .unwrap();
        let found = locator.locate_in(&machine(dir.path())).unwrap();
        assert_eq!(found.path, wrapper);
        assert_eq!(found.argv, [display(&real)]);
    }
}

// npm's `.cmd` wrappers exist only on Windows (elsewhere npm links the script itself), so
// the wrapper tests describe the Windows layout and run there only.
#[cfg(windows)]
#[test]
fn an_npm_wrapper_runs_its_script_on_node() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir
        .path()
        .join("node_modules")
        .join("@tencent-ai")
        .join("codebuddy-code")
        .join("bin");
    touch(&bin.join("codebuddy"));
    let shim = dir.path().join("codebuddy.cmd");
    touch(&shim);
    let node = dir
        .path()
        .join(if cfg!(windows) { "node.exe" } else { "node" });
    touch(&node);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["codebuddy"]
        shim = "node-script"
        "#,
    )
    .unwrap();
    let found = locator.locate_in(&machine(dir.path())).unwrap();
    assert_eq!(found.path, shim);
    assert_eq!(
        found.argv,
        [display(&node), display(&bin.join("codebuddy"))]
    );
}

/// The wrapper names the script, so a second npm package needs no code of its own
/// (Gemini CLI's `bundle/gemini.js`).
#[cfg(windows)]
#[test]
fn any_npm_wrapper_resolves_the_script_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("node_modules").join(".bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = dir
        .path()
        .join("node_modules")
        .join("@google")
        .join("gemini-cli")
        .join("bundle")
        .join("gemini.js");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    touch(&script);
    let shim = bin.join("gemini.cmd");
    std::fs::write(
        &shim,
        "@ECHO off\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\nendLocal & \"%_prog%\"  \"%dp0%\\..\\@google\\gemini-cli\\bundle\\gemini.js\" %*\r\n",
    )
    .unwrap();
    let node = bin.join(if cfg!(windows) { "node.exe" } else { "node" });
    touch(&node);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["gemini"]
        shim = "node-script"
        "#,
    )
    .unwrap();
    let found = locator.locate_in(&machine(&bin)).unwrap();
    assert_eq!(found.path, shim);
    assert_eq!(found.argv, [display(&node), display(&script)]);
}

#[cfg(windows)]
#[test]
fn a_codex_wrapper_is_replaced_by_its_vendor_binary() {
    let dir = tempfile::tempdir().unwrap();
    let exe = if cfg!(windows) { "codex.exe" } else { "codex" };
    let native = dir
        .path()
        .join("node_modules")
        .join("@openai")
        .join("codex")
        .join("node_modules")
        .join("@openai")
        .join("codex-test-x64")
        .join("vendor")
        .join("triple")
        .join("bin");
    touch(&native.join(exe));
    let shim = if cfg!(windows) {
        dir.path().join("codex.cmd")
    } else {
        dir.path().join("codex")
    };
    touch(&shim);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["codex"]
        shim = "codex-vendor"
        "#,
    )
    .unwrap();
    let found = locator.locate_in(&machine(dir.path())).unwrap();
    assert_eq!(found.argv, [display(&native.join(exe))]);
}

#[test]
fn the_environment_variable_comes_first() {
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("custom/codebuddy");
    touch(&cli);
    let on_path = dir.path().join("codebuddy");
    touch(&on_path);
    let locator: Locator = toml::from_str(
        r#"
        env = "CODEBUDDY_CLI"
        commands = ["codebuddy"]
        "#,
    )
    .unwrap();
    let mut machine = machine(dir.path());
    machine.vars = Some(BTreeMap::from([(
        "CODEBUDDY_CLI".to_owned(),
        display(&cli),
    )]));
    let found = locator.locate_in(&machine).unwrap();
    assert_eq!(found.source, CliSource::Env);
    assert_eq!(found.path, cli);
}

#[test]
fn a_configured_command_wins_over_the_description() {
    let dir = tempfile::tempdir().unwrap();
    let configured = dir.path().join("my-claude");
    touch(&configured);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        paths = ["~/.local/bin/claude"]
        "#,
    )
    .unwrap();
    let cli = Cli::new(
        vec![display(&configured), "--flag".into()],
        locator,
        Install::default(),
    );
    assert!(cli.installed());
    assert_eq!(cli.source(), Some(CliSource::Config));
    assert_eq!(
        cli.command().unwrap(),
        [display(&configured), "--flag".into()]
    );
}

#[test]
fn nothing_found_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let locator: Locator = toml::from_str(
        r#"
        env = "CROSSAGENTS_NO_SUCH_CLI"
        commands = ["crossagents-no-such-cli"]
        paths = ["~/.local/bin/crossagents-no-such-cli"]
        version = ["--version"]
        "#,
    )
    .unwrap();
    let machine = Machine {
        path: Some(Vec::new()),
        vars: Some(BTreeMap::new()),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(Vec::new()),
    };
    assert!(locator.locate_in(&machine).is_none());
    let cli = Cli::new(Vec::new(), locator, Install::default());
    assert!(!cli.installed());
    assert_eq!(cli.command(), None);
}

/// A CLI installed after the hub started is still found: a miss is not remembered.
#[test]
fn a_cli_installed_while_the_hub_runs_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let locator: Locator = toml::from_str(r#"commands = ["claude"]"#).unwrap();
    let cli = Cli::new(Vec::new(), locator, Install::default());
    let machine = machine(dir.path());
    assert!(cli.found_in(&machine).is_none());
    let shim = dir.path().join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    touch(&shim);
    let found = cli.found_in(&machine).expect("found once installed");
    assert_eq!(found.path, shim);
    assert_eq!(found.source, CliSource::Path);
}

/// A desktop app that updates removes the build directory of the build it replaces: the
/// hit is checked before it is used, and the build now there is found instead.
#[test]
fn a_removed_build_is_looked_up_again() {
    let dir = tempfile::tempdir().unwrap();
    let build = |app: &str, version: &str| {
        dir.path()
            .join("Claude-Data")
            .join(app)
            .join("claude-code")
            .join(version)
            .join("build")
            .join("claude.exe")
    };
    let older = build("app-1.0.0", "1.0.0");
    touch(&older);
    let locator: Locator = toml::from_str(
        r#"
        commands = ["claude"]
        bundled = ["%LOCALAPPDATA%/Claude-Data/*/claude-code/*/*/claude.exe"]
        "#,
    )
    .unwrap();
    let machine = Machine {
        path: Some(Vec::new()),
        vars: Some(BTreeMap::from([(
            "LOCALAPPDATA".to_owned(),
            dir.path().display().to_string(),
        )])),
        home: Some(dir.path().to_path_buf()),
        registry_path: Some(Vec::new()),
    };
    let cli = Cli::new(Vec::new(), locator, Install::default());
    assert_eq!(cli.found_in(&machine).unwrap().path, older);
    // The update removes that build and brings a newer one.
    std::fs::remove_dir_all(dir.path().join("Claude-Data").join("app-1.0.0")).unwrap();
    let newer = build("app-2.0.0", "2.0.0");
    touch(&newer);
    assert_eq!(cli.found_in(&machine).unwrap().path, newer);
}
