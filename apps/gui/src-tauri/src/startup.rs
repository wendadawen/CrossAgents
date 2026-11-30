use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use regex::Regex;
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{Hub, hub_home};

#[derive(Default)]
pub struct BundledHub {
    last_attempt: Mutex<Option<(Instant, Result<(), String>)>>,
    /// The person stopped the Hub from the UI: do not bring it back until they start it
    /// (or reopen the app, which resets this).
    manually_stopped: AtomicBool,
}

/// What `ensure_running` should do given what it saw.
#[derive(Debug, PartialEq, Eq)]
enum Launch {
    /// The Hub answers; leave it alone (even when it is older than the bundled one).
    Leave,
    /// Not running and nobody asked for it to stay down: start it.
    Start,
    /// Not running because the person stopped it.
    StayStopped,
}

fn launch_decision(healthy: bool, manually_stopped: bool) -> Launch {
    match (healthy, manually_stopped) {
        (true, _) => Launch::Leave,
        (false, true) => Launch::StayStopped,
        (false, false) => Launch::Start,
    }
}

/// `running` is older than `than` (both semver; anything unparsable is not older).
pub fn is_older(running: &str, than: &str) -> bool {
    older_than(running, than)
}

fn older_than(running: &str, than: &str) -> bool {
    matches!((Version::parse(running), Version::parse(than)), (Ok(a), Ok(b)) if a < b)
}

#[derive(Serialize)]
pub struct HubStatus {
    /// The Hub answers on its port right now.
    pub running: bool,
    pub pid: Option<u32>,
    /// Version of the running Hub (from hub.json).
    pub running_version: Option<String>,
    /// Version of the `crossagents` binary shipped inside this app (its real `--version`).
    pub shipped_version: Option<String>,
    /// Version of the desktop UI itself.
    pub ui_version: String,
    /// The shipped Hub is newer than the running one: "restart to update" is available.
    pub update_available: bool,
    /// The running Hub is older than this UI (the UI may call APIs it does not have).
    pub older_than_ui: bool,
    /// RFC 3339 start time from hub.json.
    pub started_at: Option<String>,
    pub uptime_secs: Option<u64>,
    /// The person stopped it from the UI; it stays down until `hub_start`.
    pub manually_stopped: bool,
}

#[derive(Serialize)]
pub struct HubLogs {
    /// File name only, e.g. `hub.log.2026-11-30`.
    pub file: String,
    /// The last lines, oldest first, ANSI colours stripped and credentials masked.
    pub lines: Vec<String>,
}

const LOG_READ_BYTES: u64 = 512 * 1024;
const LOG_MAX_LINES: usize = 2000;
const LOG_DEFAULT_LINES: usize = 200;

/// The last `n` lines of `text`.
fn last_lines(text: &str, n: usize) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

/// Strip ANSI escapes and mask anything that looks like a credential.
fn sanitize_line(line: &str) -> String {
    static ANSI: OnceLock<Regex> = OnceLock::new();
    static SECRET: OnceLock<Regex> = OnceLock::new();
    let ansi = ANSI.get_or_init(|| Regex::new("\x1b\\[[0-9;?]*[ -/]*[@-~]").unwrap());
    let secret = SECRET.get_or_init(|| {
        Regex::new(
            r#"(?i)((?:token|secret|password|passwd|authorization|api[_-]?key|access[_-]?key|credential)s?["']?\s*[=:]\s*["']?)[^\s"',;}]+"#,
        )
        .unwrap()
    });
    static BEARER: OnceLock<Regex> = OnceLock::new();
    let bearer = BEARER.get_or_init(|| Regex::new(r"(?i)(bearer\s+)\S+").unwrap());
    let clean = ansi.replace_all(line, "");
    let clean = bearer.replace_all(&clean, "${1}***");
    secret.replace_all(&clean, "${1}***").into_owned()
}

fn newest_log(dir: &Path) -> Option<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("hub.log"))
        })
        .collect();
    files.sort();
    files.pop()
}

fn read_logs(dir: &Path, lines: usize) -> Result<HubLogs, String> {
    use std::io::{Read, Seek, SeekFrom};
    let lines = lines.clamp(1, LOG_MAX_LINES);
    let path = newest_log(dir).ok_or("还没有 Hub 日志")?;
    let mut file = fs::File::open(&path).map_err(|err| format!("无法读取日志：{err}"))?;
    let len = file.metadata().map_err(|err| err.to_string())?.len();
    let start = len.saturating_sub(LOG_READ_BYTES);
    file.seek(SeekFrom::Start(start)).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    file.take(LOG_READ_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        // Drop the partial first line.
        text = text.split_once('\n').map(|(_, rest)| rest.to_owned()).unwrap_or_default();
    }
    Ok(HubLogs {
        file: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        lines: last_lines(&text, lines).into_iter().map(sanitize_line).collect(),
    })
}

fn uptime_secs(started_at: &str) -> Option<u64> {
    let started = time::OffsetDateTime::parse(
        started_at,
        &time::format_description::well_known::Rfc3339,
    )
    .ok()?;
    u64::try_from((time::OffsetDateTime::now_utc() - started).whole_seconds()).ok()
}

async fn healthy(client: &Client) -> bool {
    if let Ok(hub) = Hub::discover().await
        && let Ok(url) = hub.base.join("/v1/info")
    {
        client
            .get(url)
            .bearer_auth(&hub.token)
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    } else {
        false
    }
}

/// Version of the bundled `crossagents`, read once from the binary itself (the app's own
/// package version can differ from it when the bundle is only partly replaced).
pub fn shipped_version() -> Option<String> {
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            shipped_executable()
                .ok()
                .and_then(|exe| version_of(&exe).ok().flatten())
        })
        .clone()
}

/// The running Hub's version from hub.json, without checking that it answers.
pub fn running_version() -> Option<String> {
    running(&hub_home().ok()?).map(|hub| hub.version)
}

impl BundledHub {
    pub fn manually_stopped(&self) -> bool {
        self.manually_stopped.load(Ordering::SeqCst)
    }

    /// Opening the UI starts the Hub if it is down, unless the person stopped it.
    pub async fn ensure_running(&self, client: &Client) -> Result<(), String> {
        let mut last_attempt = self.last_attempt.lock().await;
        if self.manually_stopped() {
            return Err("Hub 已手动停止，点「启动」恢复".into());
        }
        if let Some((when, result)) = &*last_attempt
            && when.elapsed() < Duration::from_secs(if result.is_ok() { 5 } else { 30 })
        {
            return result.clone();
        }
        let result = match launch_decision(healthy(client).await, false) {
            Launch::Start => tauri::async_runtime::spawn_blocking(|| start(None))
                .await
                .map_err(|err| err.to_string())
                .and_then(|result| result),
            _ => Ok(()),
        };
        *last_attempt = Some((Instant::now(), result.clone()));
        result
    }

    pub async fn status(&self, client: &Client, ui_version: &str) -> HubStatus {
        let up = healthy(client).await;
        let ui_version = ui_version.to_owned();
        let manually_stopped = self.manually_stopped();
        tauri::async_runtime::spawn_blocking(move || {
            let hub = hub_home().ok().and_then(|home| running(&home)).filter(|_| up);
            let shipped_version = shipped_version();
            let running_version = hub.as_ref().map(|hub| hub.version.clone());
            let update_available = matches!((&running_version, &shipped_version),
                (Some(run), Some(ship)) if older_than(run, ship));
            let older_than_ui = running_version
                .as_deref()
                .is_some_and(|run| older_than(run, &ui_version));
            let started_at = hub.as_ref().and_then(|hub| hub.started_at.clone());
            HubStatus {
                running: up,
                pid: hub.as_ref().map(|hub| hub.pid),
                running_version,
                shipped_version,
                ui_version,
                update_available,
                older_than_ui,
                uptime_secs: started_at.as_deref().filter(|_| up).and_then(uptime_secs),
                started_at,
                manually_stopped,
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!("status task panicked"))
    }

    /// Start the Hub with the bundled binary and allow automatic starts again.
    pub async fn start(&self, client: &Client) -> Result<(), String> {
        let mut last_attempt = self.last_attempt.lock().await;
        self.manually_stopped.store(false, Ordering::SeqCst);
        *last_attempt = None;
        if healthy(client).await {
            return Ok(());
        }
        tauri::async_runtime::spawn_blocking(|| start(None))
            .await
            .map_err(|err| err.to_string())?
    }

    /// Stop the Hub (and the agents too when asked) and keep it down.
    pub async fn stop(&self, agents: bool) -> Result<(), String> {
        let mut last_attempt = self.last_attempt.lock().await;
        let result = tauri::async_runtime::spawn_blocking(move || {
            let home = hub_home()?;
            let shipped = shipped_executable()?;
            let args: &[&str] = if agents {
                &["hub", "stop", "--agents"]
            } else {
                &["hub", "stop"]
            };
            let output = run(&shipped, args, Some(&home)).map_err(|err| err.to_string())?;
            if output.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().into())
            }
        })
        .await
        .map_err(|err| err.to_string())?;
        if result.is_ok() {
            self.manually_stopped.store(true, Ordering::SeqCst);
            *last_attempt = None;
        }
        result
    }

    /// Stop the running Hub and start the bundled version ("restart to update").
    pub async fn restart(&self) -> Result<(), String> {
        let mut last_attempt = self.last_attempt.lock().await;
        self.manually_stopped.store(false, Ordering::SeqCst);
        *last_attempt = None;
        tauri::async_runtime::spawn_blocking(|| {
            let home = hub_home()?;
            start(running(&home))
        })
        .await
        .map_err(|err| err.to_string())?
    }

    pub async fn stop_all(&self) -> Result<(), String> {
        let mut last_attempt = self.last_attempt.lock().await;
        let result = tauri::async_runtime::spawn_blocking(|| {
            let home = hub_home()?;
            let shipped = shipped_executable()?;
            let output = run(&shipped, &["hub", "stop", "--agents"], Some(&home))
                .map_err(|err| err.to_string())?;
            if output.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().into())
            }
        })
        .await
        .map_err(|err| err.to_string())?;
        // Keep relays from restarting a Hub while the desktop process exits.
        *last_attempt = Some((Instant::now(), Err("正在退出 CrossAgents".into())));
        result
    }
}

pub fn logs(lines: Option<usize>) -> Result<HubLogs, String> {
    read_logs(&hub_home()?.join("logs"), lines.unwrap_or(LOG_DEFAULT_LINES))
}

#[derive(Deserialize, PartialEq, Eq)]
struct Running {
    pid: u32,
    exe: PathBuf,
    version: String,
    #[serde(default)]
    started_at: Option<String>,
}

fn running(home: &Path) -> Option<Running> {
    serde_json::from_slice(&fs::read(home.join("hub.json")).ok()?).ok()
}

fn shipped_executable() -> Result<PathBuf, String> {
    Ok(std::env::current_exe()
        .map_err(|err| err.to_string())?
        .with_file_name(hub_executable()))
}

fn start(replace: Option<Running>) -> Result<(), String> {
    let home = hub_home()?;
    let shipped = shipped_executable()?;
    let (version, result) = (|| -> std::io::Result<_> {
        let version = match version_of(&shipped)? {
            Some(version) => version,
            None => return Err(std::io::Error::other("invalid bundled Hub version")),
        };
        let exe = install(&shipped, &home, &version)?;
        if replace
            .as_ref()
            .is_some_and(|expected| running(&home).as_ref() == Some(expected))
        {
            let stopped = run(&exe, &["hub", "stop"], Some(&home))?;
            if !stopped.status.success() {
                return Err(std::io::Error::other(
                    String::from_utf8_lossy(&stopped.stderr).trim(),
                ));
            }
        }
        let output = run(&exe, &["hub", "start"], Some(&home))?;
        Ok((version, output))
    })()
    .map_err(|err| format!("无法启动随附的 Hub：{err}"))?;
    if result.status.success() {
        prune_old_versions(&home.join("bin"), &version);
        prune_old_versions(&home.join("shims"), &version);
        Ok(())
    } else {
        Err(format!(
            "无法启动随附的 Hub：{}",
            String::from_utf8_lossy(&result.stderr).trim()
        ))
    }
}

/// Best-effort cleanup of older `<home>/bin/<ver>` and `<home>/shims/<ver>` directories after
/// the current Hub version is up. Both must be removed together because `shims/<ver>` holds
/// hard links to `bin/<ver>/crossagents`. Only directories named as a valid semver different from
/// `keep` are removed; failures (for example a file held open on Windows) are ignored.
fn prune_old_versions(parent: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(parent) else {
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
        if name != keep && Version::parse(name).is_ok() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn hub_executable() -> &'static str {
    if cfg!(windows) {
        "crossagents.exe"
    } else {
        "crossagents"
    }
}

fn version_of(exe: &Path) -> std::io::Result<Option<String>> {
    let output = run(exe, &["--version"], None)?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.trim().strip_prefix("crossagents ");
    Ok(version
        .filter(|value| {
            output.status.success()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
                && value.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
        .map(str::to_owned))
}

fn install(shipped: &Path, home: &Path, version: &str) -> std::io::Result<PathBuf> {
    let directory = home.join("bin").join(version);
    let target = directory.join(hub_executable());
    if target.is_file() {
        return Ok(target);
    }
    fs::create_dir_all(&directory)?;
    let partial = tempfile::NamedTempFile::new_in(&directory)?;
    fs::copy(shipped, partial.path())?;
    match partial.persist_noclobber(&target) {
        Ok(_) => Ok(target),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists && target.is_file() => {
            Ok(target)
        }
        Err(err) => Err(err.error),
    }
}

fn run(exe: &Path, args: &[&str], home: Option<&Path>) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(exe);
    command.args(args).stdin(Stdio::null());
    if let Some(home) = home {
        command.env("CROSSAGENTS_HOME", home);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command.output()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_old_versions_removes_only_other_semver_dirs() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        for dir in ["0.3.15", "0.3.16", "0.3.18", "custom"] {
            fs::create_dir_all(base.join(dir)).unwrap();
            fs::write(base.join(dir).join("marker"), b"x").unwrap();
        }
        fs::write(base.join("0.3.14"), b"file").unwrap();

        prune_old_versions(base, "0.3.18");

        assert!(!base.join("0.3.15").exists());
        assert!(!base.join("0.3.16").exists());
        assert!(base.join("0.3.18").is_dir());
        assert!(base.join("custom").is_dir());
        assert!(base.join("0.3.14").is_file());
    }

    #[test]
    fn manual_stop_is_not_undone_by_opening_the_ui() {
        assert_eq!(launch_decision(false, false), Launch::Start);
        assert_eq!(launch_decision(false, true), Launch::StayStopped);
        assert_eq!(launch_decision(true, false), Launch::Leave);
        assert_eq!(launch_decision(true, true), Launch::Leave);
    }

    #[test]
    fn manual_stop_flag_blocks_ensure_running_until_start() {
        let hub = BundledHub::default();
        assert!(!hub.manually_stopped());
        hub.manually_stopped.store(true, Ordering::SeqCst);
        assert!(hub.manually_stopped());
    }

    #[test]
    fn an_older_hub_is_reported_not_replaced() {
        // launch_decision never asks to replace a healthy Hub, whatever its version.
        assert_eq!(launch_decision(true, false), Launch::Leave);
        assert!(older_than("0.3.70", "0.3.71"));
        assert!(!older_than("0.3.71", "0.3.71"));
        assert!(!older_than("0.3.72", "0.3.71"));
        assert!(!older_than("junk", "0.3.71"));
    }

    #[test]
    fn logs_keep_only_the_last_lines() {
        assert_eq!(last_lines("a\nb\nc\nd\n", 2), ["c", "d"]);
        assert_eq!(last_lines("a\nb", 10), ["a", "b"]);
        assert!(last_lines("", 3).is_empty());
    }

    #[test]
    fn logs_hide_colours_and_credentials() {
        let line = "\x1b[2m2026\x1b[0m GET Authorization: Bearer abc123 token=xyz api_key: \"k1\" ok";
        let clean = sanitize_line(line);
        assert!(!clean.contains("abc123") && !clean.contains("xyz") && !clean.contains("k1"), "{clean}");
        assert!(!clean.contains('\x1b') && clean.contains("ok"), "{clean}");
    }

    #[test]
    fn read_logs_picks_the_newest_file_and_tails_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("hub.log.2026-11-29"), "old\n").unwrap();
        fs::write(dir.path().join("hub.log.2026-11-30"), "1\n2\n3\ntoken=secret\n").unwrap();
        fs::write(dir.path().join("events-2026-12-01.jsonl"), "x\n").unwrap();
        let logs = read_logs(dir.path(), 2).unwrap();
        assert_eq!(logs.file, "hub.log.2026-11-30");
        assert_eq!(logs.lines, ["3", "token=***"]);
        assert!(read_logs(&dir.path().join("none"), 2).is_err());
    }
}
