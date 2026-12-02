//! What a project declares for the hub: `crossagents.toml` at the
//! root of the checkout.
//!
//! ```toml
//! [run]
//! # Run by the hub in the run's checkout before the lead lands or finishes a run that
//! # changed something; all must pass. A check with `paths` runs only when the run changed
//! # one of them: a file, or a directory and everything under it.
//! checks = [
//!     "npm run lint",
//!     { command = "cargo test --workspace", paths = ["crates", "Cargo.toml", "Cargo.lock"] },
//! ]
//! timeout_secs = 1800   # per command; default 600
//! # Toolchain defaults (`presets.rs`): left out, every preset whose marker file is at the
//! # root; listed, only those; `[]`, none.
//! presets = ["rust"]
//! # Programs the run worktree's PATH sends through the executor;
//! # left out, those the enabled presets carry (Rust: `cargo`); `[]`, none.
//! shims = ["cargo"]
//! # Run by the hub in a fresh worktree before an agent gets it, for dependencies.
//! # `dir` is relative to the checkout; `paths` are what the
//! # worktree has to have for the command to be worth running (left out: every worktree).
//! setup = [{ command = "npm ci", dir = "apps/gui", paths = ["apps/gui/package.json"] }]
//!
//! [run.env]
//! # For agents and checks in the run's worktrees, over a
//! # preset's; `false` drops a preset's. `{build}` is the worktree's own build directory,
//! # `{checkout}` the worktree.
//! CARGO_TARGET_DIR = "{build}/cargo"
//!
//! [resources]
//! # What a build in a run worktree holds while it runs: the name an
//! # executor command asks for, where it is (the same placeholders as in [run.env]), and
//! # `access = "exclusive"` (the default) or `"shared"`. A `scope` other than `local` is not
//! # supported yet (§1). A resource named here replaces the preset's of that name.
//! build = { path = "{build}/cargo", access = "exclusive" }
//! ```

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::presets::{self, Preset};

pub(crate) const FILE: &str = "crossagents.toml";

/// The environment variable agents and checks in a run worktree get the resources in: a JSON
/// array of `{"name", "path", "access"}`.
pub(crate) const RESOURCES_ENV: &str = "CROSSAGENTS_RESOURCES";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

/// The checks every run of the project must pass; none when the project declares none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunChecks {
    pub(crate) checks: Vec<RunCheck>,
    pub(crate) timeout: Duration,
}

/// One command, the paths that call for it (empty: every change does), and when it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunCheck {
    pub(crate) command: String,
    pub(crate) paths: Vec<String>,
    pub(crate) level: CheckLevel,
}

/// When a check runs (`level` in `crossagents.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CheckLevel {
    /// On every task the hub verifies, in the task's worktree, and again before the run lands
    /// or finishes, on the merged result: the fast checks worth knowing early.
    Task,
    /// Only before the run lands or finishes (the default): the slow ones, run once.
    #[default]
    Land,
}

impl CheckLevel {
    /// The value checks get in [`CHECK_LEVEL_ENV`].
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Land => "land",
        }
    }
}

/// What a check is told about the change it checks, so that a
/// project can test only what the change touches: the files it changed, newline-separated
/// and relative to the checkout, against [`BASE_ENV`]. Unset when that is not known (the
/// list could not be read, or it is too long for the environment): test everything then.
pub(crate) const CHANGED_FILES_ENV: &str = "CROSSAGENTS_CHANGED_FILES";
/// What the changes in [`CHANGED_FILES_ENV`] are against: the branch or commit the run or
/// the task started from.
pub(crate) const BASE_ENV: &str = "CROSSAGENTS_BASE";
/// `task` when the check runs on one task's worktree, `land` before the run lands or
/// finishes.
pub(crate) const CHECK_LEVEL_ENV: &str = "CROSSAGENTS_CHECK_LEVEL";
/// Past this many bytes the changed files are not passed (the environment has a limit):
/// the check sees them as unknown and tests everything.
const MAX_CHANGED_ENV: usize = 64 * 1024;

/// The environment a check gets about its change (see [`CHANGED_FILES_ENV`]). `changed`
/// is `None` when it is not known.
pub(crate) fn check_env(
    level: CheckLevel,
    base: &str,
    changed: Option<&[String]>,
) -> Vec<(String, String)> {
    let mut env = vec![(CHECK_LEVEL_ENV.to_owned(), level.as_str().to_owned())];
    if !base.is_empty() {
        env.push((BASE_ENV.to_owned(), base.to_owned()));
    }
    if let Some(changed) = changed {
        let list = changed.join("\n");
        if list.len() <= MAX_CHANGED_ENV && !list.contains('\0') {
            env.push((CHANGED_FILES_ENV.to_owned(), list));
        }
    }
    env
}

impl RunCheck {
    /// Whether a run that changed `changed` (paths relative to the checkout, `/`-separated)
    /// needs this check.
    pub(crate) fn applies_to(&self, changed: &[String]) -> bool {
        self.paths.is_empty()
            || changed.iter().any(|file| {
                self.paths.iter().any(|p| {
                    file == p
                        || file
                            .strip_prefix(p.as_str())
                            .is_some_and(|r| r.starts_with('/'))
                })
            })
    }
}

impl RunChecks {
    /// The commands a run that changed `changed` must pass; all of them when what changed is
    /// not known (empty), so that a failure to list the changes does not skip a check.
    pub(crate) fn commands_for(&self, changed: &[String]) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| changed.is_empty() || c.applies_to(changed))
            .map(|c| c.command.clone())
            .collect()
    }

    /// [`Self::commands_for`] for one task: only the checks declared `level = "task"`.
    pub(crate) fn task_commands_for(&self, changed: &[String]) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.level == CheckLevel::Task)
            .filter(|c| changed.is_empty() || c.applies_to(changed))
            .map(|c| c.command.clone())
            .collect()
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    run: Run,
    #[serde(default)]
    resources: BTreeMap<String, ResourceDecl>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Run {
    #[serde(default)]
    checks: Vec<Check>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    presets: Option<Vec<String>>,
    #[serde(default)]
    shims: Option<Vec<String>>,
    #[serde(default)]
    env: BTreeMap<String, EnvValue>,
    /// Worktree setup commands (`setup.rs`).
    #[serde(default)]
    setup: Vec<crate::setup::SetupDecl>,
}

/// One entry of `[resources]`: where the resource is (placeholders as in `[run.env]`), how it
/// is held, and whether it is this machine's.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ResourceDecl {
    path: String,
    #[serde(default)]
    access: ResourceAccess,
    #[serde(default)]
    scope: Option<String>,
}

/// How a command holds a resource: alone, or alongside others that only read it
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResourceAccess {
    Shared,
    /// The default: a build directory, or anything else one writer owns.
    #[default]
    Exclusive,
}

/// A resource of a run worktree: its name, its path (placeholders not filled in yet), and how
/// it is held.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedResource {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) access: ResourceAccess,
}

/// A value in `[run.env]`: set, or `false` to drop a preset's.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(untagged)]
enum EnvValue {
    Set(String),
    Drop(bool),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Check {
    Command(String),
    Scoped(Scoped),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scoped {
    command: String,
    /// Left out: every change calls for it.
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    level: CheckLevel,
}

/// `./crates/` and `crates\` are `crates`.
fn normalize(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_start_matches("./");
    path.trim_matches('/').to_owned()
}

/// `dir`'s file; none is an empty one. One that does not parse is an error, so that a typo
/// does not quietly turn something off.
fn read(dir: &Path) -> Result<File, String> {
    let text = match std::fs::read_to_string(dir.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {FILE}: {e}")),
    };
    toml::from_str(&text).map_err(|e| format!("{FILE} is not valid: {e}"))
}

/// The run checks `dir` declares. No file is no checks.
pub(crate) fn run_checks(dir: &Path) -> Result<RunChecks, String> {
    let file = read(dir)?;
    let mut checks = Vec::new();
    for check in file.run.checks {
        let (command, paths, level) = match check {
            Check::Command(command) => (command, Vec::new(), CheckLevel::default()),
            Check::Scoped(s) => {
                let paths = match &s.paths {
                    None => Vec::new(),
                    Some(declared) => {
                        let paths: Vec<String> = declared
                            .iter()
                            .map(|p| normalize(p))
                            .filter(|p| !p.is_empty())
                            .collect();
                        // An empty list would quietly mean "always": say so instead.
                        if paths.is_empty() {
                            return Err(format!(
                                "{FILE} is not valid: `{}` has no paths; leave `paths` out to run it on every change",
                                s.command.trim()
                            ));
                        }
                        paths
                    }
                };
                (s.command, paths, s.level)
            }
        };
        let command = command.trim().to_owned();
        if !command.is_empty() {
            checks.push(RunCheck {
                command,
                paths,
                level,
            });
        }
    }
    Ok(RunChecks {
        checks,
        timeout: file
            .run
            .timeout_secs
            .map_or(DEFAULT_TIMEOUT, Duration::from_secs),
    })
}

/// What a run worktree's environment may name: `{build}` its build directory, `{checkout}`
/// the worktree itself.
pub(crate) const PLACEHOLDERS: [&str; 2] = ["build", "checkout"];

/// The variables agents and checks get in a run worktree, placeholders not filled in yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RunEnv {
    pub(crate) vars: Vec<EnvVar>,
    /// Variables two presets set differently and the project did not settle: left unset.
    pub(crate) conflicts: Vec<Conflict>,
    /// The presets in use.
    pub(crate) presets: Vec<&'static Preset>,
    /// The worktree's resources ([`run_resources`]), placeholders not filled in yet.
    pub(crate) resources: Vec<ResolvedResource>,
    /// The programs the worktree's `PATH` sends through the executor ([`run_shims`]).
    pub(crate) shims: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnvVar {
    pub(crate) name: String,
    pub(crate) value: String,
    /// `preset rust`, or the file's name.
    pub(crate) source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Conflict {
    pub(crate) name: String,
    pub(crate) presets: Vec<&'static str>,
}

/// The presets `dir`'s file turns on: what it lists, or every one whose marker is at the root.
fn presets_for(file: &File, dir: &Path) -> Result<Vec<&'static Preset>, String> {
    match &file.run.presets {
        None => Ok(presets::detect(dir)),
        Some(names) => names
            .iter()
            .map(|name| {
                presets::get(name).ok_or_else(|| {
                    let known: Vec<&str> = presets::PRESETS.iter().map(|p| p.name).collect();
                    format!(
                        "{FILE} is not valid: there is no preset `{name}` (there are: {})",
                        known.join(", ")
                    )
                })
            })
            .collect(),
    }
}

/// The environment `dir` (a checkout) declares, with the presets it turns on.
pub(crate) fn run_env(dir: &Path) -> Result<RunEnv, String> {
    let file = read(dir)?;
    let presets = presets_for(&file, dir)?;
    let mut env = resolve(&presets, &file.run.env, &file.resources)?;
    env.shims = shims_from(&file, &presets);
    Ok(env)
}

/// What `dir`'s presets alone set: for a file that does not parse, whose mistake the checks
/// report.
pub(crate) fn preset_env(dir: &Path) -> RunEnv {
    let presets = presets::detect(dir);
    let mut env = resolve(&presets, &BTreeMap::new(), &BTreeMap::new()).unwrap_or_default();
    // No file to read: the presets' own shims, as if `[run] shims` were left out.
    env.shims = shims_from(&File::default(), &presets);
    env
}

/// The resources agents and checks hold in a run worktree: the presets', then the project's
/// over them by name, sorted by name.
#[cfg(test)]
pub(crate) fn run_resources(dir: &Path) -> Result<Vec<ResolvedResource>, String> {
    let file = read(dir)?;
    let presets = presets_for(&file, dir)?;
    resolve_resources(&presets, &file.resources)
}

/// `dir`'s `[run] shims`: what it lists; left out, those the presets it turns on carry
#[cfg(test)]
pub(crate) fn run_shims(dir: &Path) -> Result<Vec<String>, String> {
    let file = read(dir)?;
    let presets = presets_for(&file, dir)?;
    Ok(shims_from(&file, &presets))
}

/// `dir`'s `[run] setup`, as written: the commands the hub runs in a fresh worktree before an
/// agent gets it (`setup.rs`).
pub(crate) fn run_setup(dir: &Path) -> Result<Vec<crate::setup::SetupDecl>, String> {
    Ok(read(dir)?.run.setup)
}

/// [`run_shims`] for a file already read: `[run] shims` if the project says, else the presets'.
fn shims_from(file: &File, presets: &[&'static Preset]) -> Vec<String> {
    let listed: Vec<&str> = match &file.run.shims {
        Some(shims) => shims.iter().map(String::as_str).collect(),
        None => presets
            .iter()
            .flat_map(|preset| preset.shims.iter().copied())
            .collect(),
    };
    let mut shims: Vec<String> = Vec::new();
    for shim in listed {
        let shim = shim.trim();
        if !shim.is_empty() && !shims.iter().any(|s| s == shim) {
            shims.push(shim.to_owned());
        }
    }
    shims
}

fn resolve_resources(
    presets: &[&'static Preset],
    project: &BTreeMap<String, ResourceDecl>,
) -> Result<Vec<ResolvedResource>, String> {
    let mut resources: BTreeMap<String, ResolvedResource> = BTreeMap::new();
    for preset in presets {
        for &(name, path, access) in preset.resources {
            resources.insert(
                name.to_owned(),
                ResolvedResource {
                    name: name.to_owned(),
                    path: path.to_owned(),
                    access,
                },
            );
        }
    }
    for (name, decl) in project {
        check_resource(name, decl)?;
        resources.insert(
            name.clone(),
            ResolvedResource {
                name: name.clone(),
                path: decl.path.clone(),
                access: decl.access,
            },
        );
    }
    Ok(resources.into_values().collect())
}

/// A resource that is not this machine's, or cannot be a path, is a mistake: say so rather
/// than quietly treat it as a local one.
fn check_resource(name: &str, decl: &ResourceDecl) -> Result<(), String> {
    match decl.scope.as_deref() {
        None | Some("local") => {}
        Some(scope) => {
            return Err(format!(
                "{FILE} is not valid: [resources] {name} has scope = \"{scope}\"; this version \
                 has only local resources (a `shared` one would need several machines and a hub \
                 to coordinate them)"
            ));
        }
    }
    if decl.path.trim().is_empty() {
        return Err(format!(
            "{FILE} is not valid: [resources] {name} has no path"
        ));
    }
    check_placeholders(&format!("[resources] {name}.path"), &decl.path)
}

/// `resources` with their placeholders filled in, for a worktree whose build directory is
/// `build` and whose checkout is `checkout`.
pub(crate) fn fill_resources(resources: &mut [ResolvedResource], build: &Path, checkout: &Path) {
    for resource in resources {
        resource.path = fill(&resource.path, build, checkout);
    }
}

/// The value of [`RESOURCES_ENV`]: `[{"name","path","access"}]`, one per resource.
pub(crate) fn resources_json(resources: &[ResolvedResource]) -> String {
    serde_json::to_string(resources).unwrap_or_else(|_| "[]".to_owned())
}

/// The presets' variables, then the project's over them. Two presets that set one variable
/// differently set neither: picking one by order would be harder to find than none.
fn resolve(
    presets: &[&'static Preset],
    project: &BTreeMap<String, EnvValue>,
    resources: &BTreeMap<String, ResourceDecl>,
) -> Result<RunEnv, String> {
    let mut set: BTreeMap<&str, (&str, Vec<&'static str>)> = BTreeMap::new();
    let mut conflicts: BTreeMap<&str, Vec<&'static str>> = BTreeMap::new();
    for preset in presets {
        for &(name, value) in preset.env {
            if let Some(names) = conflicts.get_mut(name) {
                names.push(preset.name);
            } else if let Some((other, mut names)) = set.remove(name) {
                names.push(preset.name);
                if other == value {
                    set.insert(name, (other, names));
                } else {
                    conflicts.insert(name, names);
                }
            } else {
                set.insert(name, (value, vec![preset.name]));
            }
        }
    }
    let mut vars: BTreeMap<String, EnvVar> = set
        .into_iter()
        .map(|(name, (value, names))| {
            let var = EnvVar {
                name: name.to_owned(),
                value: value.to_owned(),
                source: format!("preset {}", names.join(", ")),
            };
            (name.to_owned(), var)
        })
        .collect();
    for (name, value) in project {
        conflicts.remove(name.as_str());
        match value {
            EnvValue::Set(value) => {
                check_placeholders(&format!("[run.env] {name}"), value)?;
                let var = EnvVar {
                    name: name.clone(),
                    value: value.clone(),
                    source: FILE.to_owned(),
                };
                vars.insert(name.clone(), var);
            }
            EnvValue::Drop(false) => {
                vars.remove(name);
            }
            EnvValue::Drop(true) => {
                return Err(format!(
                    "{FILE} is not valid: [run.env] {name} = true; give it a value, or false to drop it"
                ));
            }
        }
    }
    Ok(RunEnv {
        vars: vars.into_values().collect(),
        conflicts: conflicts
            .into_iter()
            .map(|(name, presets)| Conflict {
                name: name.to_owned(),
                presets,
            })
            .collect(),
        presets: presets.to_vec(),
        resources: resolve_resources(presets, resources)?,
        // Filled in by `run_env` and `preset_env`, which have the presets.
        shims: Vec::new(),
    })
}

/// A `{word}` that is no placeholder is a mistake, not text to pass on. `what` names the key
/// for the message, e.g. `[run.env] CARGO_TARGET_DIR`.
fn check_placeholders(what: &str, value: &str) -> Result<(), String> {
    let mut rest = value;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let word = &after[..end];
        if !PLACEHOLDERS.contains(&word) {
            return Err(format!(
                "{FILE} is not valid: {what} names {{{word}}}; the placeholders are {}",
                PLACEHOLDERS.map(|p| format!("{{{p}}}")).join(", ")
            ));
        }
        rest = &after[end + 1..];
    }
    Ok(())
}

/// `value` with its placeholders filled in.
/// The `/` right after a placeholder is the platform's, so `{build}/cargo` reads as one path.
pub(crate) fn fill(value: &str, build: &Path, checkout: &Path) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let (build, checkout) = (build.display(), checkout.display());
    value
        .replace("{build}/", &format!("{build}{sep}"))
        .replace("{build}", &build.to_string())
        .replace("{checkout}/", &format!("{checkout}{sep}"))
        .replace("{checkout}", &checkout.to_string())
}

#[cfg(test)]
mod tests;
