//! Runtime files under the CrossAgents home.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

mod confine;
mod config;

pub use confine::{
    Confined, PathSource, confine, confine_any, names_remote, precheck, refuse_remote,
    refuse_remote_in, temp_roots, without_remote,
};
pub use config::HubConfig;

pub const HOME_ENV: &str = "CROSSAGENTS_HOME";
/// Set by `hub run` in its own environment, so every process under it (runtime hosts,
/// agents, their shells) knows which hub runs it and does not stop it by mistake.
pub const HUB_HOME_ENV: &str = "CROSSAGENTS_HUB_HOME";
pub const DEFAULT_PORT: u16 = 7420;

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
}

impl Paths {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// `$CROSSAGENTS_HOME`, else `~/.crossagents`.
    pub fn from_env() -> Result<Self> {
        if let Some(home) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Ok(Self::new(home));
        }
        let user_home = dirs::home_dir().context("cannot determine the user's home directory")?;
        Ok(Self::new(user_home.join(".crossagents")))
    }

    pub fn config(&self) -> PathBuf {
        self.home.join("config.toml")
    }
    pub fn db(&self) -> PathBuf {
        self.home.join("state.db")
    }
    pub fn token(&self) -> PathBuf {
        self.home.join("token")
    }
    /// A token that only reads, for dashboards and remote viewers.
    pub fn token_read(&self) -> PathBuf {
        self.home.join("token-read")
    }
    pub fn hub_file(&self) -> PathBuf {
        self.home.join("hub.json")
    }
    pub fn lock(&self) -> PathBuf {
        self.home.join("hub.lock")
    }
    pub fn logs(&self) -> PathBuf {
        self.home.join("logs")
    }
    /// Models picked on the settings page, per plugin.
    pub fn models(&self) -> PathBuf {
        self.home.join("models.json")
    }
    /// What each CLI version did when it ran: the evidence behind "works" and "broke".
    pub fn cli_runs(&self) -> PathBuf {
        self.home.join("cli-runs.json")
    }
    /// Homes of accounts created by CrossAgents.
    pub fn accounts(&self) -> PathBuf {
        self.home.join("accounts")
    }
    /// Unified network proxy & real-IP protection config.
    pub fn network(&self) -> PathBuf {
        self.home.join("network.json")
    }
    /// External agent plugins: one directory with a `plugin.toml` each.
    pub fn plugins(&self) -> PathBuf {
        self.home.join("plugins")
    }
    /// Records of runtime hosts: agent processes that outlive the hub.
    pub fn runtimes(&self) -> PathBuf {
        self.home.join("runtimes")
    }
    /// Agents' tokens for the hub's tools, kept so agents taken over after a restart still
    /// reach them.
    pub fn agent_tokens(&self) -> PathBuf {
        self.home.join("agent-tokens.json")
    }
    /// Where the hub notes how far the event log was when it started.
    pub fn hub_state(&self) -> PathBuf {
        self.home.join("hub-state.json")
    }

    pub fn read_token(&self) -> Result<String> {
        let token = std::fs::read_to_string(self.token())
            .with_context(|| format!("cannot read {}", self.token().display()))?;
        Ok(token.trim().to_owned())
    }

    /// Returns the running hub's descriptor, if `hub.json` exists.
    pub fn read_hub_file(&self) -> Result<Option<HubFile>> {
        read_json_if_exists(&self.hub_file())
    }
}

/// Writes `bytes` to `path` so a reader sees either the old file or the new one, never a
/// half-written one: the bytes go to a temporary file beside it, which is flushed and then
/// renamed over `path`. On Windows the rename replaces an existing file (MoveFileEx with
/// MOVEFILE_REPLACE_EXISTING); a reader holding the old file open can make it fail for a
/// moment, so it is retried briefly.
static ATOMIC_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name to write"))?
        .to_string_lossy();
    let seq = ATOMIC_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // The process id and monotonic counter keep concurrent writers from colliding on one temporary file.
    let temporary = path.with_file_name(format!("{name}.{}.{seq}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let mut attempt = 0;
        loop {
            match std::fs::rename(&temporary, path) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 10 && cfg!(windows) => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(err) => return Err(err),
            }
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn read_json_if_exists<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Written to `hub.json` while the hub is running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubFile {
    pub pid: u32,
    pub port: u16,
    pub version: String,
    pub started_at: DateTime<Utc>,
    /// The executable the hub runs from. The GUI manages (starts, upgrades) only a hub that
    /// runs from its own install under `<home>/bin/`; absent when the hub cannot tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<PathBuf>,
}

#[cfg(test)]
mod tests;
