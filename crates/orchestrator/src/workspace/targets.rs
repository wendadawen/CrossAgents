use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// `<home>/worktrees/<run>/<name>`.
pub(crate) fn worktree_path(root: &Path, run: &str, name: &str) -> PathBuf {
    root.join(run).join(name)
}

/// The directory a run's build directories live in, under its worktrees: `<root>/<run>/targets`.
pub(crate) const SHARED_TARGETS: &str = "targets";

/// `<root>/<run>/targets/<tree>`: one build directory per worktree - the run's checkout is
/// `integration`, a task's is its key. The worker and the hub's checks in the same worktree
/// share it; another worktree never does, because workspace members have the same package
/// names and versions there, so their artefacts overwrite each other (fake "unresolved
/// import" errors).
pub(crate) fn target_dir(root: &Path, run: &str, tree: &str) -> PathBuf {
    worktree_path(root, run, SHARED_TARGETS).join(tree)
}

/// The environment agents and the hub's checks get when `cwd` is in one of a run's worktrees
/// under `root`: what the checkout's presets and `crossagents.toml` declare, placeholders filled in, its resources in [`project::RESOURCES_ENV`]
///, and `PATH` (§4.6): `shims` at its front when the project keeps any
/// shims, then this process's `PATH`, then `tool_dirs` (the common user-tool directories the hub
/// was given: a desktop-launched hub's `PATH` lacks them). The same for both, or they would build
/// into different directories. Empty outside a run worktree.
pub fn worktree_env(
    root: &Path,
    cwd: &Path,
    shims: Option<&Path>,
    tool_dirs: &[PathBuf],
) -> Vec<(String, String)> {
    let Some(env) = worktree_run_env(root, cwd) else {
        return Vec::new();
    };
    let mut vars: Vec<(String, String)> = env.vars.into_iter().map(|v| (v.name, v.value)).collect();
    // The executor's commands in an agent's shell and the hub's checks hold the same
    // resources, at the same paths.
    if !env.resources.is_empty() {
        vars.push((
            crate::project::RESOURCES_ENV.to_owned(),
            crate::project::resources_json(&env.resources),
        ));
    }
    // `cargo` typed in the worktree is the executor's (§4.6). A project that shims nothing
    // gets no shim directory at all, which is what `[run] shims = []` asks for.
    let shim_dir = shims.filter(|_| !env.shims.is_empty());
    if shim_dir.is_some() || !tool_dirs.is_empty() {
        vars.push(("PATH".to_owned(), path_with(shim_dir, tool_dirs)));
    }
    vars
}

/// `PATH` for a check or an agent's command: `shim_dir` first, then this process's `PATH`,
/// then the `tool_dirs` that exist, each directory once.
fn path_with(shim_dir: Option<&Path>, tool_dirs: &[PathBuf]) -> String {
    let current = std::env::var_os("PATH");
    path_with_in(shim_dir, current.as_deref(), tool_dirs)
}

/// [`path_with`] from its inputs, for tests.
pub(super) fn path_with_in(shim_dir: Option<&Path>, current: Option<&OsStr>, tool_dirs: &[PathBuf]) -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let inherited = current.map(std::env::split_paths).into_iter().flatten();
    let extra = tool_dirs.iter().filter(|dir| dir.is_dir()).cloned();
    for candidate in shim_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(inherited)
        .chain(extra)
    {
        if !candidate.as_os_str().is_empty() && !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    match std::env::join_paths(&dirs) {
        Ok(path) => path.to_string_lossy().into_owned(),
        // A `PATH` entry with a separator in it cannot be joined; the shim alone still works.
        Err(_) => shim_dir
            .map(|dir| dir.display().to_string())
            .unwrap_or_default(),
    }
}

/// [`worktree_env`] with where each variable comes from, and what was left unset.
pub(crate) fn worktree_run_env(root: &Path, cwd: &Path) -> Option<crate::project::RunEnv> {
    let (checkout, build) = worktree_dirs(root, cwd)?;
    let mut env = crate::project::run_env(&checkout).unwrap_or_else(|err| {
        tracing::warn!(checkout = %checkout.display(), error = %err, "using the presets alone");
        crate::project::preset_env(&checkout)
    });
    for var in &mut env.vars {
        if var.value.contains("{build}") {
            let _ = std::fs::create_dir_all(&build);
        }
        var.value = crate::project::fill(&var.value, &build, &checkout);
    }
    if env.resources.iter().any(|r| r.path.contains("{build}")) {
        let _ = std::fs::create_dir_all(&build);
    }
    crate::project::fill_resources(&mut env.resources, &build, &checkout);
    Some(env)
}

/// The run worktree `cwd` is in under `root`, and its build directory ([`target_dir`]). The
/// build directory lies outside every checkout, so nothing commits it, and is
/// absolute: a relative one would follow every `cd`. `None` for a directory that is nobody's
/// checkout: the build directories themselves, the run's own directory,
/// and everything outside.
pub(crate) fn worktree_dirs(root: &Path, cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let canon = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (root, cwd) = (canon(root), canon(cwd));
    let mut parts = cwd.strip_prefix(&root).ok()?.components();
    let run = parts.next()?.as_os_str().to_string_lossy().into_owned();
    let tree = parts.next()?.as_os_str().to_string_lossy().into_owned();
    // `<root>/<run>` itself is no checkout, and neither is `<run>/targets`.
    if tree == SHARED_TARGETS {
        return None;
    }
    Some((
        worktree_path(&root, &run, &tree),
        target_dir(&root, &run, &tree),
    ))
}

/// The repository's git directory, from `worktree`'s `.git` file.
fn common_dir(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let gitdir = worktree.join(text.strip_prefix("gitdir:")?.trim());
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(rel) => gitdir.join(rel.trim()),
        Err(_) => gitdir.parent()?.parent()?.to_path_buf(),
    };
    dunce::canonicalize(common).ok()
}

/// The main checkout `worktree` is a working copy of (its git directory's parent; a bare
/// repository is its own).
pub(crate) fn common_repo(worktree: &Path) -> Option<PathBuf> {
    let common = common_dir(worktree)?;
    if common.file_name()? == ".git" {
        common.parent().map(Path::to_path_buf)
    } else {
        Some(common)
    }
}

fn is_trash(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(".trash-"))
}

/// Removes one build directory, renamed to `.trash-*` first so a build that starts meanwhile
/// gets a fresh one, and a directory a process still holds (Windows refuses the rename) stays
/// for the next pass. Renaming proves nothing about use: what may go is decided by the callers
/// (`prune_run_targets`: its checkout is gone; on Unix a rename never fails, so the rules are
/// what keeps a directory a build is writing to).
fn remove_build_dir(dir: &Path, size: u64) -> Option<(PathBuf, u64)> {
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let trash = dir
        .parent()?
        .join(format!(".trash-{name}-{}", std::process::id()));
    if let Err(err) = std::fs::rename(dir, &trash) {
        // Not silent: on Windows a process still holding a file refuses the rename. The
        // directory stays, and the hub's startup sweep (`prune_build_cache`) tries again.
        tracing::warn!(dir = %dir.display(), error = %err, "build directory busy; keeping it, retrying at the next startup");
        return None;
    }
    if let Err(err) = std::fs::remove_dir_all(&trash) {
        tracing::warn!(dir = %trash.display(), error = %err, "cannot finish removing a build directory; retrying next time");
    }
    Some((dir.to_path_buf(), size))
}

/// Removes the build directories under `<root>/<run>/targets` that nothing uses any more: the
/// worktree they belong to is gone and `keep` (a task still being verified, say) does not name
/// them. Leftovers of a delete that could not finish (`.trash-*`) go too. Once none are left,
/// the `targets` directory itself goes. Blocking: sizes what it removes.
pub(crate) fn prune_run_targets(
    root: &Path,
    run: &str,
    keep: &std::collections::HashSet<String>,
) -> Vec<(PathBuf, u64)> {
    let targets = worktree_path(root, run, SHARED_TARGETS);
    let Ok(entries) = std::fs::read_dir(&targets) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    let mut left = 0;
    for dir in entries.flatten().map(|e| e.path()) {
        if is_trash(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
            continue;
        }
        if !dir.is_dir() {
            continue;
        }
        let Some(tree) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        // Its checkout is still there, or it is being verified: whatever builds there needs it.
        if keep.contains(&tree) || worktree_path(root, run, &tree).exists() {
            left += 1;
            continue;
        }
        let size = dir_size(&dir);
        match remove_build_dir(&dir, size) {
            Some(gone) => removed.push(gone),
            None => left += 1,
        }
    }
    if left == 0 {
        let _ = std::fs::remove_dir(&targets);
    }
    removed
}

/// [`prune_run_targets`] for every run under `root`, each with the build directories `keep`
/// says to leave alone (run's short id → its trees).
pub(crate) fn prune_all_targets(
    root: &Path,
    keep: &std::collections::HashMap<String, std::collections::HashSet<String>>,
) -> Vec<(PathBuf, u64)> {
    let empty = std::collections::HashSet::new();
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return removed;
    };
    for run in entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n != SHARED_TARGETS))
    {
        let Some(name) = run.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        removed.extend(prune_run_targets(
            root,
            &name,
            keep.get(&name).unwrap_or(&empty),
        ));
    }
    removed
}

/// Removes one worktree's build directory (`<run>/targets/<tree>`), then the `targets`
/// directory and the run's directory when nothing is left in them. Never recursive over
/// `targets`: other trees may still be building there. Its checkout is gone, which is what
/// makes this safe (the caller removes the checkout first). Blocking: sizes what it removes.
pub(crate) fn remove_target(root: &Path, run: &str, tree: &str) -> Vec<(PathBuf, u64)> {
    let mut removed = Vec::new();
    let dir = target_dir(root, run, tree);
    if dir.is_dir() {
        let size = dir_size(&dir);
        if let Some(gone) = remove_build_dir(&dir, size) {
            removed.push(gone);
        }
    }
    let _ = std::fs::remove_dir(worktree_path(root, run, SHARED_TARGETS));
    let _ = std::fs::remove_dir(root.join(run));
    removed
}

/// The whole build area of a run that is going away: every `<run>/targets/*` (not only the
/// ones whose checkout is gone) and the old `<run>/target`. What could not be removed is
/// returned as words; the run's directory stays when something is still in it.
pub(crate) fn remove_run_build_dirs(root: &Path, run: &str) -> Vec<(PathBuf, u64)> {
    let mut removed = Vec::new();
    let targets = worktree_path(root, run, SHARED_TARGETS);
    if let Ok(entries) = std::fs::read_dir(&targets) {
        for dir in entries.flatten().map(|e| e.path()) {
            if !dir.is_dir() {
                continue;
            }
            let size = dir_size(&dir);
            if is_trash(&dir) {
                let _ = std::fs::remove_dir_all(&dir);
                continue;
            }
            if let Some(gone) = remove_build_dir(&dir, size) {
                removed.push(gone);
            }
        }
    }
    let _ = std::fs::remove_dir(&targets);
    let _ = std::fs::remove_dir(root.join(run));
    removed
}

/// The build directories of a run that has ended: every `<run>/targets/*` except the trees
/// `keep` names (a task still being verified builds there), whether or not their checkout is
/// still there - a finished run builds nothing more, and a build directory is rebuilt by the
/// next build that needs it. Leftovers of an earlier delete (`.trash-*`) go too, and
/// `targets` itself once it is empty. The checkouts and the run's directory stay. What could
/// not be removed is logged ([`remove_build_dir`]) and retried at the next startup. Blocking:
/// sizes what it removes.
pub(crate) fn remove_run_targets_except(
    root: &Path,
    run: &str,
    keep: &std::collections::HashSet<String>,
) -> Vec<(PathBuf, u64)> {
    let mut removed = Vec::new();
    let targets = worktree_path(root, run, SHARED_TARGETS);
    let Ok(entries) = std::fs::read_dir(&targets) else {
        return removed;
    };
    for dir in entries.flatten().map(|e| e.path()) {
        if is_trash(&dir) {
            if let Err(err) = std::fs::remove_dir_all(&dir) {
                tracing::warn!(dir = %dir.display(), error = %err, "cannot finish removing a build directory; retrying at the next startup");
            }
            continue;
        }
        if !dir.is_dir() {
            continue;
        }
        let Some(tree) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if keep.contains(&tree) {
            continue;
        }
        let size = dir_size(&dir);
        if let Some(gone) = remove_build_dir(&dir, size) {
            removed.push(gone);
        }
    }
    let _ = std::fs::remove_dir(&targets);
    removed
}

/// Bytes of build output under `root`: each run's `<run>/targets/*`. Blocking: walks them.
pub(crate) fn build_cache_size(root: &Path) -> u64 {
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(root) else {
        return total;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let run = entry.path();
        total += std::fs::read_dir(&run)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| {
                        e.file_type().is_ok_and(|ft| ft.is_dir())
                            && e.file_name() == SHARED_TARGETS
                    })
                    .map(|e| dir_size(&e.path()))
                    .sum::<u64>()
            })
            .unwrap_or(0);
    }
    total
}

/// Bytes of the files under `dir`, not following links.
fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file()
                && let Ok(meta) = std::fs::symlink_metadata(entry.path())
            {
                total += meta.len();
            }
        }
    }
    total
}
