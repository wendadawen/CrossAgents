//! Executable lookup, Windows console hiding, and handle inheritance guards.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

#[derive(Debug)]
pub enum TimedOutputError {
    TimedOut,
    Io(std::io::Error),
}

impl std::fmt::Display for TimedOutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => f.write_str("timed out"),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for TimedOutputError {}

/// Kills `child` and its process tree, then reaps the child handle.
pub async fn kill_and_reap(
    child: &mut tokio::process::Child,
    tree: &mut crossagents_core::process::Tree,
) {
    tree.kill();
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
}

/// Runs `command` in a process tree, killing the tree and reaping the child on timeout.
pub async fn output_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<std::process::Output, TimedOutputError> {
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (mut child, mut tree) =
        crossagents_core::process::spawn_tree(command).map_err(TimedOutputError::Io)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read_stdout = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
        }
        buf
    });
    let read_stderr = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
        }
        buf
    });
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            kill_and_reap(&mut child, &mut tree).await;
            read_stdout.abort();
            read_stderr.abort();
            return Err(TimedOutputError::Io(err));
        }
        Err(_) => {
            kill_and_reap(&mut child, &mut tree).await;
            read_stdout.abort();
            read_stderr.abort();
            return Err(TimedOutputError::TimedOut);
        }
    };
    let (stdout, stderr) = tokio::join!(read_stdout, read_stderr);
    Ok(std::process::Output {
        status,
        stdout: stdout.unwrap_or_default(),
        stderr: stderr.unwrap_or_default(),
    })
}

/// On Windows a bare program name does not find `npx.cmd` and friends; search `PATH`
/// (and the registry `PATH`, for CLIs installed after the hub started).
pub fn resolve_program(program: &str) -> PathBuf {
    let path = PathBuf::from(program);
    if !cfg!(windows) || path.extension().is_some() || path.components().count() > 1 {
        return path;
    }
    if let Some(dirs) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&dirs) {
            for ext in ["exe", "cmd", "bat"] {
                let candidate = dir.join(program).with_extension(ext);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    let dirs = crate::locate::Machine::default().path_dirs();
    let candidate = find_in_path_in(program, Some(&dirs));
    if candidate.is_file() {
        return candidate;
    }
    path
}

/// `program` as found on `PATH` (with the Windows executable extensions), else as given.
pub fn find_in_path(program: &str) -> PathBuf {
    find_in_path_in(program, None)
}

/// [`find_in_path`], looking in `dirs` instead of this process's `PATH` when one is given
/// (tests run in parallel and must not touch the real environment).
pub fn find_in_path_in(program: &str, dirs: Option<&[PathBuf]>) -> PathBuf {
    let path = PathBuf::from(program);
    if path.components().count() > 1 {
        return path;
    }
    let inherited;
    let dirs: &[PathBuf] = match dirs {
        Some(dirs) => dirs,
        None => {
            let Some(value) = std::env::var_os("PATH") else {
                return path;
            };
            inherited = std::env::split_paths(&value).collect::<Vec<_>>();
            &inherited
        }
    };
    let exts: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    for dir in dirs {
        for ext in exts {
            let candidate = if ext.is_empty() {
                dir.join(program)
            } else {
                dir.join(program).with_extension(ext)
            };
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    path
}

#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    hide_node_child_windows(command);
}

#[cfg(not(windows))]
pub fn hide_console(_: &mut Command) {}

/// Node-based vendor CLIs (`codebuddy`, `cursor-agent`, etc.) call `child_process.exec` /
/// `execFile` / `spawnSync` internally without `windowsHide: true` (e.g. `reg query` for
/// `MachineGuid` / `ProxyEnable` / `CodePage`, `cscript`, `git rev-parse`). When the parent
/// process runs without a console (`DETACHED_PROCESS`) or inside a wrapper tree, Windows
/// allocates a visible console window (`conhost.exe`) for each of those grandchildren.
///
/// Preloading a tiny script via `NODE_OPTIONS` defaults `windowsHide` to `true` across
/// `child_process` so grandchildren stay hidden too.
#[cfg(windows)]
fn hide_node_child_windows(command: &mut Command) {
    let Some(script) = node_windows_hide_script() else {
        return;
    };
    let flag = format!("--require={}", script.display());
    let existing = command
        .as_std()
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("NODE_OPTIONS"))
        .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .or_else(|| std::env::var("NODE_OPTIONS").ok());
    let value = match existing {
        Some(cur) if cur.contains(&flag) => cur,
        Some(cur) if !cur.trim().is_empty() => format!("{cur} {flag}"),
        _ => flag,
    };
    command.env("NODE_OPTIONS", value);
}

#[cfg(windows)]
fn node_windows_hide_script() -> Option<&'static PathBuf> {
    static SCRIPT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            const SOURCE: &str = r#"try {
  const cp = require("node:child_process");
  const patch = (fn) => function (...args) {
    for (let i = 1; i < args.length; i++) {
      const a = args[i];
      if (a && typeof a === "object" && !Array.isArray(a) && !(a instanceof Date)) {
        if (a.windowsHide === undefined) args[i] = { ...a, windowsHide: true };
        return fn.apply(this, args);
      }
    }
    if (typeof args[args.length - 1] === "function") {
      args.splice(args.length - 1, 0, { windowsHide: true });
    } else {
      args.push({ windowsHide: true });
    }
    return fn.apply(this, args);
  };
  for (const k of ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork"]) {
    if (typeof cp[k] === "function") cp[k] = patch(cp[k]);
  }
} catch {}
"#;
            let path = std::env::temp_dir().join("crossagents-windows-hide.cjs");
            if std::fs::read_to_string(&path).ok().as_deref() != Some(SOURCE) {
                std::fs::write(&path, SOURCE).ok()?;
            }
            // `--require` rejects paths with spaces inside `NODE_OPTIONS`, and `temp_dir`
            // lives under `%USERPROFILE%`. If the path has spaces, skip rather than break
            // `node` startup.
            (!path.to_string_lossy().contains(' ')).then_some(path)
        })
        .as_ref()
}

/// Windows children inherit every inheritable handle of their parent, not just the ones
/// given as their stdio, and this process's own stdin, stdout and stderr are inheritable
/// when it was started with them. A long-lived child (the hub started by `hub start`, a
/// runtime host started by the hub) would then hold this process's output open: whoever
/// reads it (`hub run | tee`, a GUI, `$(crossagents hub start)`) sees no end until that
/// child exits, long after this process did.
///
/// Clears the inherit flag on this process's std handles, once. Children started with
/// [`std::process::Stdio::inherit`] still get them: the standard library duplicates the
/// handles it passes. Does nothing elsewhere: Unix descriptors are close-on-exec and a
/// child's 0, 1 and 2 are the ones it was given.
pub fn stop_inheriting_std_handles() {
    #[cfg(windows)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(windows_no_inherit);
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_no_inherit() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on handles owned by this process; failures (no such
        // handle, a console pseudo handle) are harmless and ignored.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() && handle as isize != -1 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}
