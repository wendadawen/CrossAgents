//! Shims: a program name that is really this executable, so that a command a person or an
//! agent types goes through the executor (`docs/tasks/LOCKS.md` §4.6).
//!
//! ```text
//! <home>/shims/<version>/cargo(.exe)  a hard link to the crossagents executable (a copy
//!                                     when the file system gives no hard link)
//! ```
//!
//! A run worktree's `PATH` starts with that directory (`workspace::worktree_env`), so `cargo`
//! there is this executable. It sees its own name in `argv[0]` ([`invoked_as`]), finds the real
//! `cargo` later in `PATH` ([`real`], skipping the shim's own directory), and runs it under the
//! run's `build` resource like `crossagents exec --resource build -- cargo …`.
//!
//! The directory is per version: a hub upgrade never rewrites the shim a running agent is
//! executing (on Windows that write would fail; on Unix a hard link would silently move on to
//! the new binary). Nothing here writes `.cmd` wrappers: on Windows those would hand the
//! arguments through `cmd.exe`, with its quoting and exit codes in between.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crossagents_core::exec;

use crate::Paths;

/// The programs a preset shims today: the names a shim file is made for, and the only names
/// `argv[0]` can use to enter shim mode.
pub const NAMES: &[&str] = &["cargo"];

/// `<home>/shims/<version>`: where this executable's shims are.
pub fn dir(paths: &Paths) -> PathBuf {
    paths.home.join("shims").join(env!("CARGO_PKG_VERSION"))
}

/// One shim file in `dir`: `cargo.exe` on Windows, `cargo` elsewhere.
pub fn file(dir: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        dir.join(format!("{name}.exe"))
    } else {
        dir.join(name)
    }
}

/// Makes sure every [`NAMES`] has a shim in [`dir`], and returns that directory.
///
/// Called once when the hub starts; a failure is the hub's to report and to run without
/// shims, which only means `cargo` in a run worktree does not hold `build` by itself.
pub fn ensure(paths: &Paths) -> Result<PathBuf> {
    let dir = dir(paths);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let exe = std::env::current_exe().context("cannot locate the crossagents executable")?;
    for name in NAMES {
        place(&exe, &file(&dir, name))?;
    }
    prune_old(&paths.home.join("shims"), env!("CARGO_PKG_VERSION"));
    Ok(dir)
}

/// Best-effort removal of older `<home>/shims/<version>` directories once the current version's
/// shims are in place, so old hard links do not hold deleted `bin/<version>` inodes on disk after
/// upgrades.
fn prune_old(root: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name != keep && is_version_dir(name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn is_version_dir(name: &str) -> bool {
    let core = name.split(['-', '+']).next().unwrap_or_default();
    let mut parts = core.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch]
        .into_iter()
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// `target` as `exe` itself: a hard link when the file system gives one, a copy otherwise.
///
/// Nothing is done when `target` already is that: the same file, or — after a copy — a file of
/// the same size, which for a directory named after the version is the same build of it.
fn place(exe: &Path, target: &Path) -> Result<()> {
    let Some(existing) = std::fs::metadata(target).ok().filter(|m| m.is_file()) else {
        return place_with(exe, target, |from, to| std::fs::hard_link(from, to));
    };
    let same_size = std::fs::metadata(exe).is_ok_and(|exe| exe.len() == existing.len());
    if same_size || same_file(exe, target) {
        return Ok(());
    }
    // Another executable of this version: a rebuild. Replace it — unless it is in use, which
    // on Windows a running agent's shim is. What is there is then the same version, only not
    // the latest build of it, and that is better than losing the shims.
    match std::fs::remove_file(target) {
        Ok(()) => place_with(exe, target, |from, to| std::fs::hard_link(from, to)),
        Err(error) => {
            tracing::debug!(
                target = %target.display(),
                %error,
                "cannot replace a shim that is in use; keeping it"
            );
            Ok(())
        }
    }
}

/// [`place`]'s work, with the hard link a parameter so that the copy fallback can be tested on
/// a file system that does give hard links.
fn place_with(
    exe: &Path,
    target: &Path,
    hard_link: fn(&Path, &Path) -> io::Result<()>,
) -> Result<()> {
    match hard_link(exe, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            tracing::debug!(
                exe = %exe.display(),
                target = %target.display(),
                %error,
                "cannot make a hard link for the shim; copying the executable"
            );
            std::fs::copy(exe, target).with_context(|| {
                format!(
                    "cannot copy {} to {} for the shim",
                    exe.display(),
                    target.display()
                )
            })?;
            Ok(())
        }
    }
}

/// Whether both paths are the same file (by identity, not by name).
fn same_file(left: &Path, right: &Path) -> bool {
    match (exec::path_id(left), exec::path_id(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// The shim name `argv[0]` asks for, if any: `C:\…\cargo.exe` and `cargo` are `cargo`, in any
/// case.
pub fn invoked_as(argv0: &OsStr) -> Option<&'static str> {
    let name = Path::new(argv0).file_name()?.to_string_lossy().into_owned();
    let stem = match name.to_lowercase().strip_suffix(".exe") {
        Some(_) => &name[..name.len() - 4],
        None => name.as_str(),
    };
    NAMES
        .iter()
        .copied()
        .find(|known| stem.eq_ignore_ascii_case(known))
}

/// The Rust tools a hub run may find where rustup put them when `PATH` does not name them: a
/// GUI-launched hub does not inherit the login shell's `PATH`, and rustup's `~/.cargo/bin`
/// is not on it.
const RUST_TOOLS: &[&str] = &[
    "cargo",
    "rustc",
    "rustup",
    "rustdoc",
    "rustfmt",
    "cargo-clippy",
    "clippy-driver",
];

/// The real `name` on this process's `PATH`, skipping the directory the shim is in; for a
/// Rust tool that `PATH` does not name, see [`real_in`].
pub fn real(name: &str, skip: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    real_in(name, &path, skip)
}

/// [`real`] against a `PATH` value, for tests and callers that carry their own. A Rust tool
/// `PATH` does not name is looked for in [`rust_fallback_dirs`] next, still skipping `skip`.
pub fn real_in(name: &str, path: &OsStr, skip: &Path) -> Option<PathBuf> {
    real_in_with(name, path, skip, rust_fallback_dirs)
}

/// [`real_in`] with the fallback directories given, so that a test can name its own. The
/// fallback is only computed when `PATH` has no `name` and `name` is a Rust tool.
fn real_in_with(
    name: &str,
    path: &OsStr,
    skip: &Path,
    fallback: impl FnOnce() -> Vec<PathBuf>,
) -> Option<PathBuf> {
    let skip = exec::identity(skip);
    if let Some(found) = search(std::env::split_paths(path), name, &skip) {
        return Some(found);
    }
    if !RUST_TOOLS.contains(&name) {
        return None;
    }
    search(fallback(), name, &skip)
}

/// The first directory of `dirs` holding `name`, not being `skip` (the shim's own directory,
/// compared by identity).
fn search(dirs: impl IntoIterator<Item = PathBuf>, name: &str, skip: &Path) -> Option<PathBuf> {
    for dir in dirs {
        if dir.as_os_str().is_empty() || exec::identity(&dir) == skip {
            continue;
        }
        if let Some(found) = find(&dir, name) {
            return Some(found);
        }
    }
    None
}

/// Where rustup puts a Rust tool: `$CARGO_HOME/bin` when that is set, then `~/.cargo/bin`
/// (`%USERPROFILE%\.cargo\bin` on Windows), then the common user-tool directories the drivers
/// already search for CLIs.
fn rust_fallback_dirs() -> Vec<PathBuf> {
    let cargo_home = std::env::var_os("CARGO_HOME").filter(|value| !value.is_empty());
    let home = home_dir();
    fallback_dirs_in(
        cargo_home.as_deref(),
        home.as_deref(),
        crossagents_drivers::process::common_tool_dirs(),
    )
}

/// [`rust_fallback_dirs`] from its inputs, for tests.
fn fallback_dirs_in(
    cargo_home: Option<&OsStr>,
    home: Option<&Path>,
    common: Vec<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(cargo_home) = cargo_home {
        dirs.push(Path::new(cargo_home).join("bin"));
    }
    if let Some(home) = home {
        dirs.push(home.join(".cargo").join("bin"));
    }
    dirs.extend(common);
    dirs
}

/// The user's home directory: `USERPROFILE` on Windows, `HOME` elsewhere.
fn home_dir() -> Option<PathBuf> {
    let keys = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    keys.iter()
        .find_map(|key| std::env::var_os(key).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

/// `name` in `dir`, as Windows would run it: `PATHEXT` decides which files count, in its
/// order, so `cargo.exe` and a `cargo.cmd` beside it stay apart.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
        for ext in exts.split(';').map(str::trim).filter(|ext| !ext.is_empty()) {
            let file = dir.join(format!("{name}{}", ext.to_lowercase()));
            if file.is_file() {
                return Some(file);
            }
        }
        return None;
    }
    let file = dir.join(name);
    file.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_knows_when_it_was_started_as_a_shim() {
        // A Windows path has a file name only on Windows: elsewhere its `\` is part of the name.
        let windows_path = "C:\\home\\shims\\0.1.0\\CARGO.EXE";
        let mut yes = vec!["cargo", "cargo.exe", "/home/shims/0.1.0/cargo"];
        if cfg!(windows) {
            yes.push(windows_path);
        }
        for argv0 in yes {
            assert_eq!(invoked_as(OsStr::new(argv0)), Some("cargo"), "{argv0}");
        }
        for argv0 in [
            "crossagents",
            "crossagents.exe",
            "/usr/bin/cargo-clippy",
            "",
        ] {
            assert_eq!(invoked_as(OsStr::new(argv0)), None, "{argv0}");
        }
    }

    /// A file that looks like a program: enough for the search, which is about names.
    fn program(dir: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let file = if cfg!(windows) {
            dir.join(format!("{name}.exe"))
        } else {
            dir.join(name)
        };
        std::fs::write(&file, b"not really").unwrap();
        file
    }

    #[test]
    fn the_shim_directory_is_skipped_when_looking_for_the_real_program() {
        let temp = tempfile::tempdir().unwrap();
        let shims = temp.path().join("shims");
        let real = temp.path().join("real");
        let shim = program(&shims, "cargo");
        let real = program(&real, "cargo");
        let path = std::env::join_paths([shims.as_path(), real.parent().unwrap()]).unwrap();

        // The shim's own directory comes first and is skipped: the real one is found.
        let found = real_in_with("cargo", &path, &shims, Vec::new).expect("the real cargo");
        assert_eq!(exec::identity(&found), exec::identity(&real));

        // Without the skip it would find itself, which is what it must never do.
        let found = real_in_with("cargo", &path, &temp.path().join("elsewhere"), Vec::new)
            .expect("a cargo");
        assert_eq!(exec::identity(&found), exec::identity(&shim));

        // A program that is not there is not found.
        let empty = std::env::join_paths([shims.as_path()]).unwrap();
        assert!(real_in_with("cargo", &empty, &shims, Vec::new).is_none());
    }

    /// The `PATH` a shell has when the hub was started by the desktop: the shim, and nothing
    /// that holds rustup's `cargo`.
    fn shim_only_path(shims: &Path) -> std::ffi::OsString {
        std::env::join_paths([shims]).unwrap()
    }

    #[test]
    fn a_rust_tool_missing_from_path_is_found_in_cargo_home_and_the_shim_dir_is_still_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let shims = temp.path().join("shims");
        let shim = program(&shims, "cargo");
        // `$CARGO_HOME/bin`, where rustup put cargo; the shim dir is also listed as a fallback
        // to show it is skipped there too.
        let cargo_home_bin = temp.path().join("cargo-home").join("bin");
        let rustup_cargo = program(&cargo_home_bin, "cargo");
        let path = shim_only_path(&shims);

        let found = real_in_with("cargo", &path, &shims, || {
            vec![shims.clone(), cargo_home_bin.clone()]
        })
        .expect("rustup's cargo, from the fallback");
        assert_eq!(exec::identity(&found), exec::identity(&rustup_cargo));
        assert_ne!(exec::identity(&found), exec::identity(&shim));

        // Only the shim directory as fallback: the shim is never the real program.
        assert!(real_in_with("cargo", &path, &shims, || vec![shims.clone()]).is_none());
    }

    #[test]
    fn path_wins_over_the_rust_fallback_and_only_rust_tools_fall_back() {
        let temp = tempfile::tempdir().unwrap();
        let shims = temp.path().join("shims");
        program(&shims, "cargo");
        let on_path = program(&temp.path().join("on-path"), "cargo");
        let cargo_home_bin = temp.path().join("cargo-home").join("bin");
        program(&cargo_home_bin, "cargo");
        let path = std::env::join_paths([shims.as_path(), on_path.parent().unwrap()]).unwrap();

        let found = real_in_with("cargo", &path, &shims, || vec![cargo_home_bin.clone()])
            .expect("the cargo on PATH");
        assert_eq!(exec::identity(&found), exec::identity(&on_path));

        // A tool that is not a Rust one never falls back, even where it sits.
        program(&cargo_home_bin, "not-a-rust-tool");
        let fallback = || vec![cargo_home_bin.clone()];
        let path = shim_only_path(&shims);
        assert!(real_in_with("not-a-rust-tool", &path, &shims, fallback).is_none());
    }

    #[test]
    fn the_rust_fallback_is_cargo_home_then_home_then_the_common_tool_dirs() {
        let cargo_home = Path::new("/work/cargo-home");
        let home = Path::new("/home/demo");
        let common = vec![PathBuf::from("/opt/homebrew/bin")];

        assert_eq!(
            fallback_dirs_in(Some(cargo_home.as_os_str()), Some(home), common.clone()),
            vec![
                PathBuf::from("/work/cargo-home/bin"),
                PathBuf::from("/home/demo/.cargo/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );
        // No CARGO_HOME: only the home directory's.
        assert_eq!(
            fallback_dirs_in(None, Some(home), Vec::new()),
            vec![PathBuf::from("/home/demo/.cargo/bin")]
        );
    }

    #[test]
    fn the_shim_directory_holds_one_link_per_name_and_is_left_alone_the_second_time() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::new(temp.path());
        let dir = ensure(&paths).unwrap();
        assert_eq!(dir, super::dir(&paths));
        let exe = std::env::current_exe().unwrap();
        for name in NAMES {
            let shim = file(&dir, name);
            assert!(shim.is_file(), "{}", shim.display());
            // A hard link where the file system gives one: the same file, not a copy.
            assert_eq!(
                std::fs::metadata(&shim).unwrap().len(),
                std::fs::metadata(&exe).unwrap().len()
            );
            assert!(
                same_file(&exe, &shim),
                "{} is not the executable",
                shim.display()
            );
        }

        // Again: the file is already the executable, so it is not rewritten.
        let shim = file(&dir, "cargo");
        let before = std::fs::metadata(&shim).unwrap();
        ensure(&paths).unwrap();
        let after = std::fs::metadata(&shim).unwrap();
        assert_eq!(before.len(), after.len());
        assert!(same_file(&exe, &shim));
    }

    #[test]
    fn a_hard_link_that_fails_leaves_a_copy() {
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("crossagents.exe");
        std::fs::write(&exe, b"the executable").unwrap();
        let target = temp.path().join("shims").join("cargo.exe");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();

        // A file system without hard links (a network share, a different volume) fails here.
        place_with(&exe, &target, |_, _| {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        })
        .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"the executable");
        assert!(!same_file(&exe, &target), "the fallback must copy");
    }

    #[test]
    fn a_stale_shim_of_another_build_is_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("crossagents.exe");
        std::fs::write(&exe, b"the new executable").unwrap();
        let target = temp.path().join("shims").join("cargo.exe");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"old").unwrap();

        place(&exe, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"the new executable");
        assert!(same_file(&exe, &target));
    }

    #[test]
    fn ensure_prunes_old_version_dirs_and_keeps_current_and_non_versions() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::new(temp.path());
        let shims_root = temp.path().join("shims");
        let old = shims_root.join("0.0.1");
        let other = shims_root.join("notes");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(old.join("cargo"), b"stale").unwrap();
        std::fs::write(other.join("keep.txt"), b"ok").unwrap();
        std::fs::write(shims_root.join("0.0.2"), b"file").unwrap();

        let dir = ensure(&paths).unwrap();

        assert!(dir.is_dir());
        assert!(!old.exists(), "old shim version dir should be pruned");
        assert!(other.is_dir(), "non-version dir should stay untouched");
        assert!(shims_root.join("0.0.2").is_file(), "plain files should stay untouched");
    }
}
