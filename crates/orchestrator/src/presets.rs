//! The little the hub knows about toolchains: what a project
//! whose checkout has a marker file at its root gets in its run worktrees' environment, and
//! which lines in a failed check's output may come from a build running at the same time. The
//! rest of the hub knows no language; a project overrides or turns these off in
//! `crossagents.toml`.

use std::path::Path;

use crate::project::ResourceAccess;

/// One toolchain's defaults.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Preset {
    pub(crate) name: &'static str,
    /// Any of these at the checkout's root turns it on.
    pub(crate) markers: &'static [&'static str],
    /// Variables for agents and checks in a run worktree; values may hold placeholders
    /// (`project::PLACEHOLDERS`).
    pub(crate) env: &'static [(&'static str, &'static str)],
    /// Local resources a build there holds: name, path template
    /// (placeholders as in `env`), access. The project replaces one by name.
    pub(crate) resources: &'static [(&'static str, &'static str, ResourceAccess)],
    /// Programs the run worktree's `PATH` sends through the executor; the
    /// project's `[run] shims` replaces the list.
    pub(crate) shims: &'static [&'static str],
    /// Signs in a failed check's output that the failure may come from another build at
    /// the same time: noted, never taken as proof (`running::in_use_failure` is).
    pub(crate) hints: &'static [&'static str],
}

pub(crate) const PRESETS: &[Preset] = &[Preset {
    name: "rust",
    markers: &["Cargo.toml"],
    // Each worktree builds apart: workspace members have the same names and versions in
    // every worktree, so their artefacts would overwrite each other.
    env: &[("CARGO_TARGET_DIR", "{build}/cargo")],
    // The same directory as `CARGO_TARGET_DIR`: two cargos on it must not run at once
    //.
    resources: &[("build", "{build}/cargo", ResourceAccess::Exclusive)],
    // `cargo` in a run worktree holds `build` without the agent asking.
    shims: &["cargo"],
    // MSVC cannot open an output file (one a test still runs, or anything else); cargo
    // waits for another cargo's lock, and may well succeed after.
    hints: &["LNK1104", "Blocking waiting for file lock"],
}];

pub(crate) fn get(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

/// The presets whose marker is at `dir`'s root.
pub(crate) fn detect(dir: &Path) -> Vec<&'static Preset> {
    PRESETS
        .iter()
        .filter(|p| p.markers.iter().any(|m| dir.join(m).is_file()))
        .collect()
}
