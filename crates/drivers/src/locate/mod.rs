//! Finding a vendor CLI on this machine, from its agent description.
//!
//! The description says where to look; this module does the looking, the same way for every
//! vendor: `native_command` first, then `env`, `PATH`, the vendor's own install paths, and the
//! copy another app keeps. A hit then goes through the description's named `shim`, for the two
//! cases a path cannot express: npm wrappers that must be run through `node` (their arguments
//! would not survive `cmd.exe`'s quoting), and Codex's wrapper, whose vendor binary has to be
//! started directly (killing the wrapper would leave the child running).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crossagents_core::{CliSource, Located};
use serde::{Deserialize, Deserializer};

use crate::process::find_in_path_in;

mod paths;
mod probe;
#[cfg(test)]
mod tests;

pub(crate) use paths::first_file;
use paths::{display, expand, registry_path, same_dir, shim};
pub use probe::Cli;

/// The key a setting is given under (`windows`, `macos`, `linux`).
pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// A setting for every system (`paths = [...]`), or one per system
/// (`[locate.paths] windows = [...]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerOs<T> {
    all: Option<T>,
    by_os: BTreeMap<String, T>,
}

impl<T> Default for PerOs<T> {
    fn default() -> Self {
        Self {
            all: None,
            by_os: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OsRepr<T> {
    All(T),
    ByOs(BTreeMap<String, T>),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PerOs<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match OsRepr::deserialize(deserializer)? {
            OsRepr::All(value) => Self {
                all: Some(value),
                by_os: BTreeMap::new(),
            },
            OsRepr::ByOs(by_os) => Self { all: None, by_os },
        })
    }
}

impl<T> PerOs<T> {
    /// The value for this system.
    pub fn get(&self) -> Option<&T> {
        self.by_os.get(os_name()).or(self.all.as_ref())
    }

    /// The value for `os`, for tests.
    pub fn get_for(&self, os: &str) -> Option<&T> {
        self.by_os.get(os).or(self.all.as_ref())
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_none() && self.by_os.is_empty()
    }
}

/// One way to install a CLI: `[[install.methods]]`.
///
/// `run` and `upgrade` are argv, never a shell line: the hub starts the program itself.
/// When a pipe is needed, the interpreter that reads it is written out (`bash -c`,
/// `powershell -Command`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct InstallMethod {
    /// Names the way it installs (`native`, `npm`); also what `installed_via` reports.
    pub id: String,
    /// Systems it is for (`windows`, `macos`, `linux`); empty means all of them.
    pub os: Vec<String>,
    /// Programs that have to be on `PATH` for this method to be usable (`npm`).
    pub requires: Vec<String>,
    /// The command that installs the CLI, as argv.
    pub run: Vec<String>,
    /// The command that upgrades what this method installed; without one, `run` again.
    pub upgrade: Option<Vec<String>>,
}

impl InstallMethod {
    /// Whether this method is for this system and has what it needs.
    pub fn usable(&self, machine: &Machine) -> bool {
        let this_os = self.os.is_empty() || self.os.iter().any(|os| os == os_name());
        if !this_os {
            return false;
        }
        if self.requires.is_empty() {
            return true;
        }
        let dirs = machine.path_dirs();
        self.requires
            .iter()
            .all(|name| find_in_path_in(name, Some(&dirs)).is_file())
    }

    /// The command that upgrades a CLI this method installed.
    pub fn upgrade_command(&self) -> Vec<String> {
        self.upgrade.clone().unwrap_or_else(|| self.run.clone())
    }

    /// The command as one line to copy, quoting what has spaces in it.
    pub fn line(&self) -> String {
        argv_line(&self.run)
    }
}

/// `argv` as a line a person can paste into a terminal.
pub fn argv_line(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if arg.chars().any(char::is_whitespace) {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What `[install]` says: shown to the person, and run by the hub only when the person
/// presses install or upgrade.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Install {
    /// The command that installs the CLI, e.g. `npm install -g @tencent-ai/codebuddy-code`.
    /// A fallback when `methods` has none for this machine: what it says is shown, never run.
    pub hint: Option<String>,
    pub docs: Option<String>,
    /// What to do after installing (sign in), part of the "not installed" message.
    pub login: Option<String>,
    /// Why another app's copy does not do, part of that message.
    pub notes: Option<String>,
    /// What the CLI is called in that message (`CodeBuddy`); the plugin's name by default.
    pub label: Option<String>,
    /// How to install it, in the order to try them: the first one this machine can use wins.
    pub methods: Vec<InstallMethod>,
}

impl Install {
    pub fn is_empty(&self) -> bool {
        self.hint.is_none()
            && self.docs.is_none()
            && self.login.is_none()
            && self.notes.is_none()
            && self.label.is_none()
            && self.methods.is_empty()
    }

    /// What `other` says wins; what it leaves out stays.
    pub fn merge(&mut self, other: &Self) {
        for (mine, theirs) in [
            (&mut self.hint, &other.hint),
            (&mut self.docs, &other.docs),
            (&mut self.login, &other.login),
            (&mut self.notes, &other.notes),
            (&mut self.label, &other.label),
        ] {
            if theirs.is_some() {
                *mine = theirs.clone();
            }
        }
        if !other.methods.is_empty() {
            self.methods = other.methods.clone();
        }
    }

    /// The first method this machine can use.
    pub fn method_for(&self, machine: &Machine) -> Option<&InstallMethod> {
        self.methods.iter().find(|method| method.usable(machine))
    }

    /// The method that put the file at `path` there, when its path says which one did: npm
    /// installs under `node_modules` (or a `.cmd` shell), the vendors' own installers beside
    /// the user's programs. The table is here, keyed by method id, rather than regular
    /// expressions in the description: a path is a fact about npm, not about one vendor.
    ///
    /// A description with one usable method needs no guessing: that is the method.
    pub fn method_of(&self, path: &Path, machine: &Machine) -> Option<&InstallMethod> {
        let mut usable = self.methods.iter().filter(|method| method.usable(machine));
        let first = usable.next()?;
        let mut rest = usable.peekable();
        if rest.peek().is_none() {
            return Some(first);
        }
        std::iter::once(first)
            .chain(rest)
            .find(|method| path_says(&method.id, path))
    }

    /// The command that installs it here, as one line; the old `hint` when the description
    /// names no usable method, so a "not installed" message still says something.
    pub fn hint_for(&self, machine: &Machine) -> Option<String> {
        self.method_for(machine)
            .map(InstallMethod::line)
            .or_else(|| self.hint.clone())
            .or_else(|| self.methods.first().map(InstallMethod::line))
    }

    /// The command that installs it here, as argv.
    pub fn install_command(&self, machine: &Machine) -> Option<Vec<String>> {
        self.method_for(machine).map(|method| method.run.clone())
    }

    /// The command that upgrades it here, and whether upgrading is this description's to do.
    ///
    /// A copy another app keeps is the desktop app's to update, and a program the person
    /// named themselves (`config` / `env`) is theirs: neither is touched. What an install
    /// method put there is upgraded by that method.
    pub fn upgrade_for(
        &self,
        source: CliSource,
        path: &Path,
        machine: &Machine,
    ) -> Option<Vec<String>> {
        match source {
            CliSource::Config | CliSource::Env | CliSource::Bundled => None,
            CliSource::Path | CliSource::Native => self
                .method_of(path, machine)
                .map(InstallMethod::upgrade_command),
        }
    }

    /// What to say when a session is asked of a CLI this machine does not have: what to
    /// install, how to sign in, and why another app's copy is not used.
    pub fn missing_message(&self, name: &str, machine: &Machine) -> Option<String> {
        let hint = self.hint_for(machine)?;
        let label = self.label.as_deref().unwrap_or(name);
        let mut text = format!("the {label} CLI is not installed: run `{hint}`");
        if let Some(login) = self.login.as_deref().filter(|l| !l.is_empty()) {
            text.push_str(", ");
            text.push_str(login);
        }
        text.push('.');
        if let Some(notes) = self.notes.as_deref().filter(|n| !n.is_empty()) {
            text.push(' ');
            text.push_str(notes);
        }
        Some(text)
    }
}

/// Whether a file at `path` was put there by the method called `id`.
fn path_says(id: &str, path: &Path) -> bool {
    let text = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    match id {
        // `npm install -g` writes into <prefix>/node_modules/<scope>/<package>.
        "npm" => text.contains("/node_modules/"),
        // The vendors' own installers write beside the user's programs.
        "native" => !text.contains("/node_modules/"),
        _ => false,
    }
}

/// Where an agent's CLI is, as its description states it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Locator {
    /// Environment variable that names the CLI; checked before `commands`.
    pub env: PerOs<String>,
    /// Names to look up on `PATH`.
    pub commands: PerOs<Vec<String>>,
    /// Files to try in order; `~`, `%VAR%`, `$VAR` and `*` are expanded.
    pub paths: PerOs<Vec<String>>,
    /// Copies another app keeps for itself; the newest one wins.
    pub bundled: PerOs<Vec<String>>,
    /// How to get from a wrapper to the real program: `codex-vendor`, `node-script` or
    /// `batch-exe`.
    pub shim: Option<String>,
    /// Arguments that print the version (`--version`).
    pub version: PerOs<Vec<String>>,
}

/// What a lookup reads besides the filesystem: this process's own environment normally, a
/// test's own when it gives one (tests run in parallel and must not touch the real one).
#[derive(Debug, Clone, Default)]
pub struct Machine {
    /// `PATH`, as directories.
    pub path: Option<Vec<PathBuf>>,
    pub vars: Option<BTreeMap<String, String>>,
    /// What `~` means.
    pub home: Option<PathBuf>,
    /// The directories the registry adds beyond `path`; `None` reads them on Windows, and a
    /// test that must not touch the real registry gives `Some(Vec::new())`.
    pub registry_path: Option<Vec<PathBuf>>,
}

impl Machine {
    pub(super) fn var(&self, name: &str) -> Option<String> {
        match &self.vars {
            Some(vars) => vars.get(name).cloned(),
            None => std::env::var(name).ok(),
        }
    }

    pub(super) fn home(&self) -> Option<PathBuf> {
        if let Some(home) = &self.home {
            return Some(home.clone());
        }
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        std::env::var_os(key).map(PathBuf::from)
    }

    /// Where a program is looked up: this process's `PATH`, then what the registry says the
    /// `PATH` is now.
    ///
    /// A hub runs for a long time. A CLI installed while it runs lands in a directory that
    /// was not in the `PATH` the hub inherited at start (the installer adds it to the user's
    /// environment, which this process never sees again), so the registry is read as well.
    /// Only the lookup is affected: the hub's own environment is left alone, and sessions
    /// start the program by the absolute path that was found.
    pub(crate) fn path_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = match &self.path {
            Some(dirs) => dirs.clone(),
            None => std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
        };
        let extra = match &self.registry_path {
            Some(dirs) => dirs.clone(),
            None => registry_path().unwrap_or_default(),
        };
        for dir in extra {
            if !dirs.iter().any(|have| same_dir(have, &dir)) {
                dirs.push(dir);
            }
        }
        dirs
    }
}

/// Whether two directories name the same place, for the merge above (Windows ignores case).

impl Locator {
    pub fn is_empty(&self) -> bool {
        self.env.is_empty()
            && self.commands.is_empty()
            && self.paths.is_empty()
            && self.bundled.is_empty()
            && self.shim.is_none()
            && self.version.is_empty()
    }

    /// What `other` says wins; what it leaves out stays.
    pub fn merge(&mut self, other: &Self) {
        if !other.env.is_empty() {
            self.env = other.env.clone();
        }
        if !other.commands.is_empty() {
            self.commands = other.commands.clone();
        }
        if !other.paths.is_empty() {
            self.paths = other.paths.clone();
        }
        if !other.bundled.is_empty() {
            self.bundled = other.bundled.clone();
        }
        if other.shim.is_some() {
            self.shim = other.shim.clone();
        }
        if !other.version.is_empty() {
            self.version = other.version.clone();
        }
    }

    /// The CLI this description names, on this machine.
    pub fn locate(&self) -> Option<Located> {
        self.locate_in(&Machine::default())
    }

    /// [`Self::locate`], reading `machine` instead of this process's environment.
    pub fn locate_in(&self, machine: &Machine) -> Option<Located> {
        if let Some(var) = self.env.get()
            && let Some(value) = machine.var(var).filter(|value| !value.is_empty())
        {
            let path = self.resolve_in(&value, machine);
            return Some(self.launch(vec![display(&path)], path, CliSource::Env, machine));
        }
        let dirs = machine.path_dirs();
        for name in self.commands.get().into_iter().flatten() {
            let path = find_in_path_in(name, Some(&dirs));
            if path.is_file() {
                return Some(self.launch(vec![display(&path)], path, CliSource::Path, machine));
            }
        }
        for pattern in self.paths.get().into_iter().flatten() {
            if let Some(path) = first_file(pattern, machine) {
                return Some(self.launch(vec![display(&path)], path, CliSource::Native, machine));
            }
        }
        // A copy another app keeps is already the real program: no shim to see through.
        if let Some(path) = self.newest_bundled(machine) {
            return Some(Located {
                argv: vec![display(&path)],
                path,
                source: CliSource::Bundled,
                version: None,
            });
        }
        None
    }

    /// `program` resolved as this description resolves a program: a path as it is, a bare name
    /// on `PATH`, and for one of the description's own names, its install paths and the copies
    /// another app keeps.
    pub fn resolve_in(&self, program: &str, machine: &Machine) -> PathBuf {
        let given = Path::new(program);
        if given.components().count() > 1 {
            return given.to_path_buf();
        }
        let on_path = find_in_path_in(program, Some(&machine.path_dirs()));
        if on_path.is_file() {
            return on_path;
        }
        let described = self
            .commands
            .get()
            .is_some_and(|names| names.iter().any(|name| name == program));
        if described {
            if let Some(found) = self.first_path(machine) {
                return found;
            }
            if let Some(found) = self.newest_bundled(machine) {
                return found;
            }
        }
        on_path
    }

    /// The program `argv` names, as this description would find it (shim included), with the
    /// rest of the arguments after it.
    pub fn resolve(&self, argv: &[String], machine: &Machine) -> Vec<String> {
        let Some((program, rest)) = argv.split_first() else {
            return Vec::new();
        };
        let path = self.resolve_in(program, machine);
        let mut located = self.launch(vec![display(&path)], path, CliSource::Config, machine);
        located.argv.extend(rest.iter().cloned());
        located.argv
    }

    /// `program` resolved to the file it names, as [`Self::resolve_in`] does it on this
    /// machine.
    pub fn locate_program(&self, program: &str) -> PathBuf {
        self.resolve_in(program, &Machine::default())
    }

    /// Everywhere this description looked on `machine`, in the order it looked: what a
    /// failure report lists when a successful command left no usable program behind.
    pub fn searched(&self, machine: &Machine) -> Vec<String> {
        let mut places = Vec::new();
        if let Some(var) = self.env.get() {
            places.push(format!("${var}"));
        }
        let dirs = machine.path_dirs();
        for name in self.commands.get().into_iter().flatten() {
            let found = find_in_path_in(name, Some(&dirs));
            places.push(format!("PATH: {name} ({})", found.display()));
        }
        for pattern in self.paths.get().into_iter().flatten() {
            places.push(match first_file(pattern, machine) {
                Some(path) => path.display().to_string(),
                None => format!("{} (not there)", pattern),
            });
        }
        for pattern in self.bundled.get().into_iter().flatten() {
            places.push(format!("{pattern} (a copy another app keeps)"));
        }
        places
    }

    /// The first of `paths` that exists.
    fn first_path(&self, machine: &Machine) -> Option<PathBuf> {
        self.paths
            .get()
            .into_iter()
            .flatten()
            .find_map(|pattern| first_file(pattern, machine))
    }

    /// The newest file the `bundled` patterns name (a desktop app keeps one per build).
    fn newest_bundled(&self, machine: &Machine) -> Option<PathBuf> {
        self.bundled
            .get()
            .into_iter()
            .flatten()
            .flat_map(|pattern| expand(pattern, machine))
            .filter(|path| path.is_file())
            .filter_map(|path| Some((std::fs::metadata(&path).ok()?.modified().ok()?, path)))
            .max()
            .map(|(_, path)| path)
    }

    /// A located CLI, with the description's shim applied.
    fn launch(
        &self,
        mut argv: Vec<String>,
        path: PathBuf,
        source: CliSource,
        machine: &Machine,
    ) -> Located {
        if let Some(name) = &self.shim
            && let Some(replacement) = shim(name, &path, machine)
        {
            argv = replacement;
        }
        Located {
            argv,
            path,
            source,
            version: None,
        }
    }
}
