//! Shared helpers for built-in account providers: status defaults, CLI lookup,
//! ephemeral local ports, and mtime/size-cached transcript scanning.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crossagents_core::{Account, AccountStatus, CoreError, SessionUsage};
use crossagents_drivers::locate::Cli;

pub(crate) type ScanEntry = (SystemTime, u64, Option<SessionUsage>);

/// Returns a blank [`AccountStatus`] with all fields zeroed/empty.
pub(crate) fn blank_account_status() -> AccountStatus {
    AccountStatus {
        logged_in: false,
        auth_mode: None,
        email: None,
        plan: None,
        subscription_until: None,
        rate_limits: Vec::new(),
        limit_reached: false,
        credits: None,
        limits: Vec::new(),
        reset_credits: Vec::new(),
        source: None,
        as_of: None,
        note: None,
        login_unknown: false,
    }
}

/// Resolves a provider's CLI either lazily from the built-in locator or from a fixed test list.
pub(crate) enum CliLookup {
    /// Look up the CLI on demand so an install while the hub runs is picked up.
    Live(Option<Cli>),
    /// A fixed command (or `None` to simulate an uninstalled CLI) for tests.
    #[cfg(test)]
    Fixed(Option<Vec<String>>),
}

impl CliLookup {
    pub(crate) fn live(plugin: &str) -> Self {
        Self::Live(crate::builtin::cli(plugin))
    }

    pub(crate) fn command(&self) -> Option<Vec<String>> {
        match self {
            Self::Live(cli) => cli.as_ref().and_then(Cli::command),
            #[cfg(test)]
            Self::Fixed(command) => command.clone(),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }
}

/// Assembles `(env, env_remove)` for a CLI login command from system proxy defaults,
/// `base_env`, the account's proxy/egress policy, and a flavor-specific `prepare_env` pass.
pub(crate) fn login_env<F>(
    account: &Account,
    base_env: impl IntoIterator<Item = (String, String)>,
    prepare_env: F,
) -> (BTreeMap<String, String>, Vec<String>)
where
    F: FnOnce(&mut Vec<(String, String)>) -> Vec<String>,
{
    let combined: Vec<_> = crossagents_drivers::process::system_proxy_env()
        .into_iter()
        .chain(base_env)
        .collect();
    let mut combined =
        crate::proxy_env_with_base(combined, account.proxy.as_deref(), account.egress);
    let mut env_remove = prepare_env(&mut combined);
    let (env, proxy_remove) = crate::split_login_env(combined);
    env_remove.extend(proxy_remove);
    env_remove.sort();
    env_remove.dedup();
    (env, env_remove)
}

/// Returns a loopback TCP port that was unbound a moment ago.
pub(crate) fn free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

/// Lists transcript files at `<home>/projects/<directory>/<session id>.jsonl`.
pub(crate) fn project_transcript_files(home: &Path) -> Vec<PathBuf> {
    let Ok(projects) = std::fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    projects
        .flatten()
        .filter_map(|dir| std::fs::read_dir(dir.path()).ok())
        .flat_map(|files| files.flatten().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect()
}

/// Scans `files`, reusing cached [`SessionUsage`] entries whose `(mtime, len)` match and
/// running `scan` in `spawn_blocking` only for new or changed files.
pub(crate) async fn scan_cached_sessions<F>(
    files: Vec<PathBuf>,
    cache: &Mutex<HashMap<PathBuf, ScanEntry>>,
    label: &'static str,
    scan: F,
) -> Result<Vec<SessionUsage>, CoreError>
where
    F: Fn(&Path) -> Option<SessionUsage> + Send + Sync + 'static,
{
    let mut result = Vec::with_capacity(files.len());
    let mut to_scan = Vec::new();
    {
        let guard = crate::lock_unpoisoned(cache);
        for path in files {
            let Ok(meta) = path.metadata() else { continue };
            let key = (
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
            );
            match guard.get(&path) {
                Some((m, l, usage)) if (*m, *l) == key => result.extend(usage.clone()),
                _ => to_scan.push((path, key)),
            }
        }
    }
    let scanned = tokio::task::spawn_blocking(move || {
        to_scan
            .into_iter()
            .map(|(path, key)| {
                let usage = scan(&path);
                (path, key, usage)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| CoreError::Storage(format!("cannot scan {label}: {e}")))?;
    let mut guard = crate::lock_unpoisoned(cache);
    for (path, (modified, len), usage) in scanned {
        result.extend(usage.clone());
        guard.insert(path, (modified, len, usage));
    }
    result.sort_by_key(|s| std::cmp::Reverse(s.started_at));
    Ok(result)
}
