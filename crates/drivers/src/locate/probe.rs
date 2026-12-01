//! CLI discovery handle, background `--version` probing, and version caching.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crossagents_core::{CliSource, CliStatus, Located};
use tokio::process::Command;

use crate::process::hide_console;

use super::paths::display;
use super::{Install, Locator, Machine};

/// How long a CLI gets to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a failed version probe stands before it is tried again. A CLI that could not
/// answer just now (it was being installed, or its runtime was busy) may answer later; a
/// successful answer is kept with the file it came from and needs no retry.
pub(super) const VERSION_RETRY: Duration = Duration::from_secs(60);

/// A CLI the description names, as this machine has it now.
///
/// The lookup itself is not kept: it is a filesystem walk, cheap next to the session it
/// precedes, and a hub outlives installs and updates. A hit is reused only while the file it
/// named is still there -- a desktop app that updates removes the build directory of the
/// build it replaces -- and a miss is never reused, so a CLI installed while the hub runs is
/// found. What is worth keeping, asking the CLI its version, is cached by (path, modification
/// time).
#[derive(Clone)]
pub struct Cli {
    inner: std::sync::Arc<CliInner>,
}

struct CliInner {
    /// `native_command`: this wins over everything the description says.
    configured: Vec<String>,
    locator: Locator,
    install: Install,
    /// Where the description came from, reported with the status.
    described_by: Option<String>,
    /// How long a version probe gets: [`VERSION_TIMEOUT`], shorter in tests.
    version_timeout: Duration,
    cache: std::sync::Mutex<Cache>,
}

#[derive(Default)]
pub(super) struct Cache {
    /// The last hit, reused while `path` is still a file (never for a copy another app
    /// keeps: a desktop app that updates leaves the old build in place).
    pub(super) found: Option<Located>,
    /// What the version probe last answered, for one (path, modification time).
    pub(super) version: Option<VersionEntry>,
    /// The probe running for a file, if one is.
    pub(super) probing: Option<Probe>,
    /// Hands out [`Probe::id`]: a probe that was forgotten while it ran must not clear the
    /// flag of the probe that replaced it, or a status read would see no probe and start yet
    /// another one.
    pub(super) probes: u64,
}

/// A version probe that is out.
pub(super) struct Probe {
    id: u64,
    path: PathBuf,
}

pub(super) struct VersionEntry {
    pub(super) path: PathBuf,
    /// `None` when the file's modification time cannot be read: the entry is then keyed by
    /// path alone. A failure is still remembered for [`VERSION_RETRY`] — not remembering it
    /// made every status read start another probe.
    pub(super) modified: Option<SystemTime>,
    pub(super) value: Option<String>,
    /// When a failed probe was made; `None` when it answered.
    pub(super) failed_at: Option<Instant>,
}

impl Cli {
    pub fn new(configured: Vec<String>, locator: Locator, install: Install) -> Self {
        Self {
            inner: std::sync::Arc::new(CliInner {
                configured,
                locator,
                install,
                described_by: None,
                version_timeout: VERSION_TIMEOUT,
                cache: std::sync::Mutex::default(),
            }),
        }
    }

    /// Where the description that says all this came from (`built-in`, a manifest's path).
    pub fn with_description(mut self, described_by: Option<String>) -> Self {
        std::sync::Arc::get_mut(&mut self.inner)
            .expect("a fresh Cli has no other owner")
            .described_by = described_by;
        self
    }

    /// A shorter version timeout, so a test that waits for one does not wait five seconds.
    #[cfg(test)]
    pub(super) fn with_version_timeout(mut self, timeout: Duration) -> Self {
        std::sync::Arc::get_mut(&mut self.inner)
            .expect("a fresh Cli has no other owner")
            .version_timeout = timeout;
        self
    }

    /// A CLI at `argv`, as a configuration names it (tests, and callers without a
    /// description).
    pub fn at(argv: Vec<String>) -> Self {
        Self::new(argv, Locator::default(), Install::default())
    }

    pub fn configured(&self) -> &[String] {
        &self.inner.configured
    }

    pub fn locator(&self) -> &Locator {
        &self.inner.locator
    }

    pub fn install(&self) -> &Install {
        &self.inner.install
    }

    pub(super) fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.inner.cache.lock().expect("cli cache")
    }

    /// The CLI as it is now.
    fn found(&self) -> Option<Located> {
        self.found_in(&Machine::default())
    }

    /// [`Self::found`], on `machine` rather than this process's environment (tests).
    pub(super) fn found_in(&self, machine: &Machine) -> Option<Located> {
        let mut cache = self.cache();
        if let Some(found) = &cache.found
            && found.path.is_file()
            // A copy another app keeps is scanned again every time: a desktop app that
            // updates brings a newer build than the one remembered, and a CLI installed on
            // `PATH` afterwards should win over it.
            && found.source != CliSource::Bundled
        {
            return Some(found.clone());
        }
        // Not found last time, or what was found is gone: look again.
        let found = self.find_in(machine);
        cache.found = found.clone();
        found
    }

    /// Drops what the last lookup and the version cache remember: after an install or an
    /// upgrade the next lookup looks again, and the version is asked for the new file.
    ///
    /// A probe that is out is not cancelled, but it stops owning the "probing" flag: the next
    /// status read asks the file as it is now, and that older answer must not clear the flag
    /// of the newer probe.
    pub fn forget(&self) {
        let mut cache = self.cache();
        cache.found = None;
        cache.version = None;
        cache.probing = None;
    }

    /// Looks again, cache aside (after an install or an upgrade).
    pub fn relocate(&self) -> Option<Located> {
        self.forget();
        self.found()
    }

    /// Where the description would look on this machine, for a failure report: the
    /// variable, the names on `PATH`, the paths tried, the copies another app keeps.
    pub fn searched(&self) -> Vec<String> {
        self.inner.locator.searched(&Machine::default())
    }

    /// Whether the description can install its CLI on this machine, and with what.
    pub fn install_command(&self) -> Option<Vec<String>> {
        self.inner.install.install_command(&Machine::default())
    }

    fn find_in(&self, machine: &Machine) -> Option<Located> {
        let inner = &self.inner;
        if let Some(first) = inner.configured.first() {
            let path = inner.locator.resolve_in(first, machine);
            let mut argv = vec![display(&path)];
            argv.extend(inner.configured[1..].iter().cloned());
            return Some(inner.locator.launch(argv, path, CliSource::Config, machine));
        }
        inner.locator.locate_in(machine)
    }

    /// The arguments that launch it, when it is on this machine.
    pub fn command(&self) -> Option<Vec<String>> {
        self.found().map(|found| found.argv)
    }

    /// The file that was found.
    pub fn path(&self) -> Option<PathBuf> {
        self.found().map(|found| found.path)
    }

    pub fn source(&self) -> Option<CliSource> {
        self.found().map(|found| found.source)
    }

    /// The name the description looks for (`codex`), for the arguments a driver adds itself.
    pub fn default_name(&self) -> Option<String> {
        self.inner
            .locator
            .commands
            .get()
            .and_then(|names| names.first().cloned())
    }

    pub fn installed(&self) -> bool {
        self.found().is_some()
    }

    /// `argv` with its program resolved as the description resolves one.
    pub fn launch(&self, argv: &[String]) -> Vec<String> {
        self.inner.locator.resolve(argv, &Machine::default())
    }

    /// What to say when a session is asked of a CLI that is not installed.
    pub fn missing_message(&self, name: &str) -> Option<String> {
        self.inner
            .install
            .missing_message(name, &Machine::default())
    }

    /// Where the CLI is, and what installing it takes.
    ///
    /// The version is reported only once it has been asked: `/v1/plugins` must not wait for
    /// a subprocess, so a stale one is asked for in the background and the next call reports
    /// it (`None` meanwhile).
    pub async fn status(&self) -> CliStatus {
        self.status_in(&Machine::default()).await
    }

    /// [`Self::status`], on `machine` rather than this process's environment (tests).
    pub async fn status_in(&self, machine: &Machine) -> CliStatus {
        let mut located = self.found_in(machine);
        if let Some(found) = &mut located {
            match self.known_version(found) {
                Some(version) => found.version = version,
                None => {
                    found.version = None;
                    self.ask_in_background(found);
                }
            }
        }
        let install = &self.inner.install;
        // What upgrading would run, or nothing when it is not this description's to do.
        let upgrade_command = located
            .as_ref()
            .and_then(|found| install.upgrade_for(found.source, &found.path, machine));
        // Read after the lookup: a version nobody asked for yet was asked for above, and the
        // answer says whether that probe is still out.
        let probing = located.as_ref().is_some_and(|found| self.probing(found));
        CliStatus {
            probing,
            installed_via: located.as_ref().and_then(|found| {
                install
                    .method_of(&found.path, machine)
                    .map(|method| method.id.clone())
            }),
            install_command: install.install_command(machine),
            can_upgrade: upgrade_command.is_some(),
            upgrade_command,
            described_by: self.inner.described_by.clone(),
            located,
            install_hint: install.hint_for(machine),
            docs: install.docs.clone(),
        }
    }

    /// What `<argv> <version args>` prints, asked again when the file changed since it was
    /// last asked (5 s at most).
    pub async fn version(&self) -> Option<String> {
        self.version_in(&Machine::default()).await
    }

    /// [`Self::version`], on `machine` rather than this process's environment (tests).
    pub async fn version_in(&self, machine: &Machine) -> Option<String> {
        let found = self.found_in(machine)?;
        if let Some(value) = self.known_version(&found) {
            return value;
        }
        // Asked here and waited for, but a status read meanwhile must say a probe is out.
        // When one is already out for this file it is not repeated: this answer is the one it
        // will give, and only the probe that owns the flag clears it.
        let probe = self.mark_probing(&found);
        self.ask(probe, found).await
    }

    /// The version last asked for this very file: `None` when it has not been asked for this
    /// (path, modification time) yet, or when a failed answer is old enough to ask again.
    ///
    /// A success is kept. A failure is not kept for good: a CLI that could not answer while
    /// it was being installed, or whose runtime was busy, may answer a minute later. A file
    /// whose modification time cannot be read is keyed by its path alone, and its failure is
    /// remembered the same way -- otherwise every status read would ask again at once.
    pub(super) fn known_version(&self, found: &Located) -> Option<Option<String>> {
        let cache = self.cache();
        let entry = cache.version.as_ref()?;
        if entry.path != found.path || entry.modified != modified(&found.path) {
            return None;
        }
        if entry.value.is_some() {
            return Some(entry.value.clone());
        }
        let failed_at = entry.failed_at?;
        (failed_at.elapsed() < VERSION_RETRY).then_some(None)
    }

    /// Asks the version without waiting for it: `/v1/plugins` reports it once it answers.
    fn ask_in_background(&self, found: &Located) {
        let Some(probe) = self.mark_probing(found) else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            // No runtime to ask from (a lookup-only test): nothing to wait for.
            self.release(probe);
            return;
        };
        let cli = self.clone();
        let found = found.clone();
        runtime.spawn(async move {
            cli.ask(Some(probe), found).await;
        });
    }

    /// Whether a version probe for `found` is running now.
    pub(super) fn probing(&self, found: &Located) -> bool {
        self.cache()
            .probing
            .as_ref()
            .is_some_and(|probe| probe.path == found.path)
    }

    /// Notes that `found` is being asked its version; `None` when it already is, so no second
    /// probe is started for the same file.
    pub(super) fn mark_probing(&self, found: &Located) -> Option<u64> {
        let mut cache = self.cache();
        if cache
            .probing
            .as_ref()
            .is_some_and(|probe| probe.path == found.path)
        {
            return None;
        }
        cache.probes += 1;
        let id = cache.probes;
        cache.probing = Some(Probe {
            id,
            path: found.path.clone(),
        });
        Some(id)
    }

    /// Clears the flag `id` set, unless a newer probe owns it now.
    pub(super) fn release(&self, id: u64) {
        let mut cache = self.cache();
        if cache.probing.as_ref().is_some_and(|probe| probe.id == id) {
            cache.probing = None;
        }
    }

    /// Asks the version and keeps it with the file it came from.
    ///
    /// Whatever the answer -- a version, nothing, a timeout -- the flag this probe set is
    /// cleared here, so a status read never reports a probe that is over. An answer is kept
    /// even when a refresh forgot this probe meanwhile: it is about the same (path, time).
    async fn ask(&self, probe: Option<u64>, found: Located) -> Option<String> {
        let value = self.read_version(&found).await;
        if let Some(id) = probe {
            self.release(id);
        }
        let mut cache = self.cache();
        // The modification time now, not before: what the answer is about.
        let modified = modified(&found.path);
        cache.version = Some(VersionEntry {
            path: found.path,
            modified,
            failed_at: value.is_none().then(Instant::now),
            value: value.clone(),
        });
        value
    }

    async fn read_version(&self, found: &Located) -> Option<String> {
        let args = self.inner.locator.version.get()?;
        let (program, rest) = found.argv.split_first()?;
        let mut command = Command::new(program);
        command
            .args(rest)
            .args(args)
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .env("DISABLE_AUTOUPDATER", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        crate::process::apply_cli_path(&mut command, Path::new(program));
        hide_console(&mut command);
        let child = command.spawn().ok()?;
        let pid = child.id();
        let output = match tokio::time::timeout(
            self.inner.version_timeout,
            child.wait_with_output(),
        )
        .await
        {
            Ok(output) => output.ok()?,
            Err(_) => {
                // A `.cmd` is started through `cmd.exe`, which starts the real program: killing
                // the wrapper alone would leave that program running with the pipes it was
                // given, so the whole tree goes. Waiting for none of it: this must return.
                kill_tree(pid);
                return None;
            }
        };
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        parse_version(&text)
    }
}

/// Kills `pid` and the programs it started, without waiting for any of them.
fn kill_tree(pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `std::process`, not tokio's: this is started and left alone, and a dropped tokio
        // child with `kill_on_drop` would kill the killer.
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    // Elsewhere the child is the program itself, and `kill_on_drop` is enough.
    #[cfg(not(windows))]
    let _ = pid;
}

/// When `path` was last changed: the other half of the version cache's key.
pub(super) fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// The first version-shaped word in `text`: `2.1.304` in `2.1.304 (Claude Code)`,
/// `0.158.0` in `codex-cli 0.158.0`.
pub(super) fn parse_version(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
        let digits = word.strip_prefix('v').unwrap_or(word);
        version_word(digits).then(|| digits.to_owned())
    })
}

/// Whether `word` is a version: dotted numbers, and optionally a build or prerelease suffix
/// after `-` or `+` — Cursor prints `2026.10.22-27dcf5f`, and `1.2.3-beta.1` is as much a
/// version as `1.2.3`. The whole word is kept: the suffix is part of the version.
///
/// Two numbers are the least a version has: `10-20` is a range, `1` is a count.
fn version_word(word: &str) -> bool {
    let (numbers, suffix) = match word.find(['-', '+']) {
        Some(at) => (&word[..at], Some(&word[at + 1..])),
        None => (word, None),
    };
    let parts: Vec<&str> = numbers.split('.').collect();
    if parts.len() < 2
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    match suffix {
        None => true,
        Some(suffix) => {
            suffix.chars().any(|c| c.is_ascii_alphanumeric())
                && suffix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        }
    }
}
