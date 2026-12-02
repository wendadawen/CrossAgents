//! The data-format mark: a clean start when the data directory is of another format.
//!
//! `<home>/data-format` holds one integer. When the directory already has data but the mark
//! is missing or differs from [`DATA_FORMAT`], the data is of an older format: it is moved,
//! whole, into a sibling `<home>-backup-<YYYYMMDD-HHMMSS>` directory and the hub starts from
//! blank. There is no migration: raise [`DATA_FORMAT`] by one whenever the data changes in a
//! way an older hub's data cannot be read.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;

/// The format of the data this build writes.
pub const DATA_FORMAT: u32 = 2;

/// The mark file in the data directory.
pub const MARK_FILE: &str = "data-format";

/// Entries of the data directory that stay where they are on a fresh start: the installed hub
/// programs, external plugin manifests, the running hub's lock, the hand-written config, logs,
/// shadow executables, and the network and proxy settings (read as they are; a file of the wrong
/// shape is an error for the person to fix).
pub const KEEP: [&str; 8] = [
    "bin",
    "plugins",
    "hub.lock",
    "config.toml",
    "network.json",
    "egress-proxies.json",
    "logs",
    "shadow",
];

/// Entries that do not count as data when deciding whether the directory is blank.
fn is_data(name: &str) -> bool {
    !KEEP.contains(&name) && name != MARK_FILE && !name.starts_with('.')
}

/// What a fresh start did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshStart {
    pub backup: PathBuf,
}

impl FreshStart {
    /// The notice for the person.
    pub fn notice(&self) -> String {
        format!("旧版数据已移到 {}，账号要重新登录", self.backup.display())
    }
}

fn read_mark(home: &Path) -> Option<u32> {
    std::fs::read_to_string(home.join(MARK_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn write_mark(home: &Path) -> Result<()> {
    std::fs::write(home.join(MARK_FILE), format!("{DATA_FORMAT}\n"))
        .with_context(|| format!("cannot write {}", home.join(MARK_FILE).display()))
}

/// Makes the data directory the current format. Returns what was moved away, if anything.
///
/// `stop_agents` runs first when old data is found, before anything is moved: it ends the
/// background agent processes the old data still has running.
pub async fn ensure<F, Fut>(home: &Path, stop_agents: F) -> Result<Option<FreshStart>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    ensure_at(home, Local::now().format("%Y%m%d-%H%M%S").to_string(), stop_agents).await
}

/// [`ensure`] with the backup's time stamp given.
pub async fn ensure_at<F, Fut>(
    home: &Path,
    stamp: String,
    stop_agents: F,
) -> Result<Option<FreshStart>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    if read_mark(home) == Some(DATA_FORMAT) {
        return Ok(None);
    }
    let mut moving = Vec::new();
    for entry in std::fs::read_dir(home).with_context(|| format!("cannot read {}", home.display()))? {
        let entry = entry?;
        if is_data(&entry.file_name().to_string_lossy()) {
            moving.push(entry.file_name());
        }
    }
    if moving.is_empty() {
        write_mark(home)?;
        return Ok(None);
    }
    stop_agents().await;
    let name = home
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".crossagents".into());
    let backup = home.with_file_name(format!("{name}-backup-{stamp}"));
    std::fs::create_dir_all(&backup)
        .with_context(|| format!("cannot create {}", backup.display()))?;
    for entry in moving {
        std::fs::rename(home.join(&entry), backup.join(&entry)).with_context(|| {
            format!(
                "cannot move {} to {}",
                home.join(&entry).display(),
                backup.display()
            )
        })?;
    }
    write_mark(home)?;
    tracing::info!(backup = %backup.display(), "旧版数据已移到备份目录，账号要重新登录");
    Ok(Some(FreshStart { backup }))
}

/// Stops the agent processes the old data's `runtimes/` still records, with the hub's own
/// stop logic for runtime hosts.
pub async fn stop_old_hosts(runtimes: PathBuf) {
    use crossagents_drivers::host;
    host::enable(host::Settings {
        command: Vec::new(),
        dir: runtimes,
    });
    host::discover().await;
    host::release_unclaimed().await;
    host::disable();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fresh_dir_with_logs_shadow_and_hidden_os_files_does_not_trigger_fresh_start() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".crossagents");
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::create_dir_all(home.join("shadow")).unwrap();
        std::fs::create_dir_all(home.join("plugins/custom")).unwrap();
        std::fs::write(home.join("logs/hub.log.2026-12-01"), "startup").unwrap();
        std::fs::write(home.join("shadow/crossagents"), "bin").unwrap();
        std::fs::write(home.join("plugins/custom/plugin.toml"), "name = \"custom\"\n").unwrap();
        std::fs::write(home.join(".DS_Store"), [0u8, 1, 2]).unwrap();

        let res = ensure_at(&home, "20261201-120000".into(), || async {
            panic!("stop_agents must not run for a fresh directory");
        })
        .await
        .unwrap();
        assert_eq!(res, None);
        assert_eq!(
            std::fs::read_to_string(home.join(MARK_FILE)).unwrap().trim(),
            DATA_FORMAT.to_string()
        );
        assert!(home.join("logs/hub.log.2026-12-01").is_file());
        assert!(home.join("shadow/crossagents").is_file());
        assert!(home.join("plugins/custom/plugin.toml").is_file());
        assert!(home.join(".DS_Store").is_file());
        assert!(!dir.path().join(".crossagents-backup-20261201-120000").exists());
    }

    #[tokio::test]
    async fn old_data_keeps_logs_shadow_and_hidden_files_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".crossagents");
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::create_dir_all(home.join("shadow")).unwrap();
        std::fs::write(home.join("logs/hub.log"), "keep").unwrap();
        std::fs::write(home.join("shadow/exe"), "keep").unwrap();
        std::fs::write(home.join(".DS_Store"), "keep").unwrap();
        std::fs::write(home.join("state.db"), "old-db").unwrap();

        let res = ensure_at(&home, "20261201-120001".into(), || async {})
            .await
            .unwrap()
            .expect("old state.db should trigger FreshStart");
        assert!(res.backup.join("state.db").is_file());
        assert!(!home.join("state.db").exists());
        assert!(home.join("logs/hub.log").is_file());
        assert!(home.join("shadow/exe").is_file());
        assert!(home.join(".DS_Store").is_file());
    }
}
