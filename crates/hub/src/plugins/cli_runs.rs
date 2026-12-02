//! What each CLI version did when it ran, kept in `<home>/cli-runs.json`: the evidence
//! behind "this version works with CrossAgents" and "this version broke on its first run".
//!
//! A run counts as ok once the driver parsed an event the CLI itself sent (the handshake);
//! it counts as a protocol failure only when the CLI could not be talked to at all (it left
//! without a parsable event, a flag was refused, its output could not be read). Quotas,
//! networks and models are not the version's fault and are never recorded here. The newer
//! of the two records decides.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use crossagents_core::{ExitCause, SessionEvent, SessionEventKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SelfCheckRecord {
    /// `ok`, `auth_required`, `quota_error`, `network_error`, `protocol_failed`, or `failed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub checked_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub plugin: String,
    pub path: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_protocol_fail_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_self_check: Option<SelfCheckRecord>,
}

impl Record {
    /// Whether the latest word on this version is a protocol failure.
    pub(crate) fn failing(&self) -> bool {
        match (self.last_ok_at, self.last_protocol_fail_at) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(ok), Some(fail)) => fail > ok,
        }
    }

    pub(crate) fn working(&self) -> bool {
        self.last_ok_at.is_some() && !self.failing()
    }
}

/// How a CLI version stands, for the GUI.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct VersionStanding {
    /// `verified`, `known_good`, `untried` or `protocol_failed`.
    pub status: &'static str,
    pub last_ok_at: Option<DateTime<Utc>>,
    pub last_protocol_fail_at: Option<DateTime<Utc>>,
    pub fail_message: Option<String>,
    /// Another version of the plugin that last worked here, when this one fails.
    pub last_good_version: Option<String>,
    /// Outcome of the most recent explicit `立即自检` run on this version.
    pub self_check: Option<SelfCheckRecord>,
}

pub(crate) struct CliRuns {
    path: Option<PathBuf>,
    records: RwLock<BTreeMap<String, Record>>,
}

fn key(plugin: &str, path: &str, version: &str) -> String {
    format!("{plugin}|{path}|{version}")
}

impl CliRuns {
    /// Reads `path`; a missing or unreadable file starts with no evidence.
    pub(crate) fn load(path: PathBuf) -> Self {
        let records = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                tracing::warn!("ignoring {}: {err}", path.display());
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Self {
            path: Some(path),
            records: RwLock::new(records),
        }
    }

    /// Evidence kept in memory only, for tests and hubs without a home.
    pub(crate) fn in_memory() -> Self {
        Self {
            path: None,
            records: RwLock::new(BTreeMap::new()),
        }
    }

    pub(crate) fn get(&self, plugin: &str, path: &str, version: &str) -> Option<Record> {
        crate::read_unpoisoned(&self.records)
            .get(&key(plugin, path, version))
            .cloned()
    }

    pub(crate) fn record_ok(&self, plugin: &str, path: &str, version: &str) {
        self.update(plugin, path, version, |record| {
            record.last_ok_at = Some(Utc::now());
        });
    }

    pub(crate) fn record_protocol_fail(&self, plugin: &str, path: &str, version: &str, message: &str) {
        let message: String = message.chars().take(500).collect();
        self.update(plugin, path, version, |record| {
            record.last_protocol_fail_at = Some(Utc::now());
            record.fail_message = Some(message);
        });
    }

    pub(crate) fn record_self_check(
        &self,
        plugin: &str,
        path: &str,
        version: &str,
        status: &str,
        message: Option<&str>,
        latency_ms: Option<u64>,
    ) {
        let now = Utc::now();
        let trimmed = message
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(500).collect::<String>());
        self.update(plugin, path, version, |record| {
            record.last_self_check = Some(SelfCheckRecord {
                status: status.to_owned(),
                message: trimmed.clone(),
                checked_at: now,
                latency_ms,
            });
            if status == "ok" {
                record.last_ok_at = Some(now);
            } else if status == "protocol_failed" {
                record.last_protocol_fail_at = Some(now);
                record.fail_message = trimmed.clone();
            }
        });
    }

    /// Clears stored `auth_required` self-check outcomes for `plugin` once any account finishes
    /// logging in, so stale auth banners disappear without forcing a manual re-check.
    pub(crate) fn clear_auth_required(&self, plugin: &str) -> bool {
        let mut records = crate::write_unpoisoned(&self.records);
        let mut changed = false;
        for record in records.values_mut() {
            if record.plugin == plugin
                && record
                    .last_self_check
                    .as_ref()
                    .is_some_and(|check| check.status == "auth_required")
            {
                record.last_self_check = None;
                changed = true;
            }
        }
        if changed {
            self.persist(&records);
        }
        changed
    }

    fn update(&self, plugin: &str, path: &str, version: &str, change: impl FnOnce(&mut Record)) {
        let mut records = crate::write_unpoisoned(&self.records);
        let record = records
            .entry(key(plugin, path, version))
            .or_insert_with(|| Record {
                plugin: plugin.to_owned(),
                path: path.to_owned(),
                version: version.to_owned(),
                ..Record::default()
            });
        change(record);
        self.persist(&records);
    }

    fn persist(&self, records: &BTreeMap<String, Record>) {
        let Some(file) = &self.path else { return };
        match serde_json::to_vec_pretty(records) {
            Ok(bytes) => {
                if let Err(err) = crate::paths::write_atomic(file, &bytes) {
                    tracing::warn!("cannot write {}: {err}", file.display());
                }
            }
            Err(err) => tracing::warn!("cannot serialize CLI runs: {err}"),
        }
    }

    /// How `version` of `plugin` at `path` stands. `verified` says the driver was verified
    /// on this version's series: it counts as working until a run says otherwise.
    pub(crate) fn standing(
        &self,
        plugin: &str,
        path: &str,
        version: &str,
        verified: bool,
    ) -> VersionStanding {
        let record = self.get(plugin, path, version).unwrap_or_default();
        let status = if record.failing() {
            "protocol_failed"
        } else if verified {
            "verified"
        } else if record.working() {
            "known_good"
        } else {
            "untried"
        };
        let last_good_version = (status == "protocol_failed")
            .then(|| self.last_good(plugin, version))
            .flatten();
        VersionStanding {
            status,
            last_ok_at: record.last_ok_at,
            last_protocol_fail_at: record.last_protocol_fail_at,
            fail_message: record.fail_message.filter(|_| status == "protocol_failed"),
            last_good_version,
            self_check: record.last_self_check,
        }
    }

    /// The other version of `plugin` that worked most recently.
    fn last_good(&self, plugin: &str, except: &str) -> Option<String> {
        crate::read_unpoisoned(&self.records)
            .values()
            .filter(|r| r.plugin == plugin && r.version != except && r.working())
            .max_by_key(|r| r.last_ok_at)
            .map(|r| r.version.clone())
    }
}

/// Whether a session's error or exit message says the CLI could not be talked to, rather
/// than that the vendor refused the work (quota, rate limit, network, model). Only judged
/// for sessions in which the driver never parsed an event of the CLI's own.
pub(crate) fn protocol_failure(message: &str) -> bool {
    let lower = message.to_lowercase();
    const NOT_THE_VERSION: &[&str] = &[
        "429",
        "rate limit",
        "rate_limit",
        "quota",
        "usage limit",
        "credit",
        "billing",
        "network",
        "timed out",
        "timeout",
        "connection",
        "dns",
        "econn",
        "proxy",
        "certificate",
        "unauthorized",
        "401",
        "403",
        "login",
        "not logged in",
        "api key",
        "api_key",
        // Missing auth credentials are a user sign-in error, not a protocol break,
        // even though the CLI exits non-zero.
        "auth",
        "credential",
        "sign in",
        "sign-in",
        "model",
        "overloaded",
        "503",
        "502",
        "killed",
        "cancel",
    ];
    if NOT_THE_VERSION.iter().any(|word| lower.contains(word)) {
        return false;
    }
    const PROTOCOL: &[&str] = &[
        "before the turn ended",
        "unknown flag",
        "unknown option",
        "unrecognized option",
        "unrecognized argument",
        "unexpected argument",
        "unknown argument",
        "invalid option",
        "cannot parse",
        "could not parse",
        "failed to parse",
        "parse error",
        "unexpected token",
        "crashed",
    ];
    PROTOCOL.iter().any(|word| lower.contains(word))
}

/// Watches one session's events for the evidence: the first event the driver parsed from
/// the CLI's own output (the handshake) records the version as working; a protocol failure
/// before any such event records it as broken. Each at most once per session.
pub(crate) struct Witness {
    runs: Arc<CliRuns>,
    plugin: String,
    path: String,
    version: String,
    done: bool,
}

impl Witness {
    pub(crate) fn new(runs: Arc<CliRuns>, plugin: String, path: String, version: String) -> Self {
        Self {
            runs,
            plugin,
            path,
            version,
            done: false,
        }
    }

    /// Looks at one event; returns what it recorded, if anything.
    pub(crate) fn observe(&mut self, event: &SessionEvent) -> Option<bool> {
        if self.done {
            return None;
        }
        match &event.kind {
            SessionEventKind::Error { message } if protocol_failure(message) => {
                self.fail(message);
                Some(false)
            }
            SessionEventKind::Exited {
                message,
                cause: Some(ExitCause::Crashed),
                ..
            } if protocol_failure(message) => {
                self.fail(message);
                Some(false)
            }
            // Only real model output or tool activity proves the CLI works end-to-end;
            // auth/quota/network errors or synthetic lifecycle events must never mark a CLI
            // version `known_good`.
            SessionEventKind::Output { text, .. } if !text.trim().is_empty() => {
                self.done = true;
                self.runs.record_ok(&self.plugin, &self.path, &self.version);
                Some(true)
            }
            SessionEventKind::ToolCall { .. }
            | SessionEventKind::ToolOutput { .. }
            | SessionEventKind::ToolDetail { .. } => {
                self.done = true;
                self.runs.record_ok(&self.plugin, &self.path, &self.version);
                Some(true)
            }
            _ => None,
        }
    }

    /// Called with what ended a session that never got going (an open or a turn that
    /// failed): records a protocol failure when nothing was recorded yet and the message
    /// says the CLI could not be talked to. Returns whether it recorded one.
    pub(crate) fn conclude(&mut self, message: &str) -> bool {
        if self.done || !protocol_failure(message) {
            return false;
        }
        self.fail(message);
        true
    }

    /// Whether this session already recorded its evidence.
    pub(crate) fn recorded(&self) -> bool {
        self.done
    }

    fn fail(&mut self, message: &str) {
        self.done = true;
        tracing::warn!(
            plugin = %self.plugin,
            version = %self.version,
            message,
            "the CLI failed before it said anything the driver could read"
        );
        self.runs
            .record_protocol_fail(&self.plugin, &self.path, &self.version, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_record_decides_and_is_kept_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cli-runs.json");
        let runs = CliRuns::load(file.clone());
        assert_eq!(
            runs.standing("claude", "/w", "1.0.0", false).status,
            "untried"
        );
        assert_eq!(
            runs.standing("claude", "/w", "1.0.0", true).status,
            "verified"
        );

        runs.record_ok("claude", "/w", "1.0.0");
        assert_eq!(
            runs.standing("claude", "/w", "1.0.0", false).status,
            "known_good"
        );

        std::thread::sleep(std::time::Duration::from_millis(5));
        runs.record_protocol_fail(
            "claude",
            "/w",
            "1.1.0",
            "claude exited before the turn ended",
        );
        let failed = runs.standing("claude", "/w", "1.1.0", false);
        assert_eq!(failed.status, "protocol_failed");
        assert_eq!(failed.last_good_version.as_deref(), Some("1.0.0"));
        assert!(
            failed
                .fail_message
                .unwrap()
                .contains("before the turn ended")
        );
        // A failure beats the seed list.
        assert_eq!(
            runs.standing("claude", "/w", "1.1.0", true).status,
            "protocol_failed"
        );

        std::thread::sleep(std::time::Duration::from_millis(5));
        runs.record_ok("claude", "/w", "1.1.0");
        let again = CliRuns::load(file);
        let fixed = again.standing("claude", "/w", "1.1.0", false);
        assert_eq!(fixed.status, "known_good");
        assert_eq!(fixed.fail_message, None);
        assert_eq!(fixed.last_good_version, None);
    }

    #[test]
    fn only_talking_failures_count_against_a_version() {
        assert!(protocol_failure("claude exited before the turn ended"));
        assert!(protocol_failure("error: unknown flag: --output-format"));
        assert!(protocol_failure("error: unexpected argument '--foo' found"));
        assert!(protocol_failure("claude crashed (exit code 2)"));
        assert!(!protocol_failure("429 Too Many Requests"));
        assert!(!protocol_failure(
            "rate limit reached before the turn ended"
        ));
        assert!(!protocol_failure("network error: connection reset"));
        assert!(!protocol_failure("model gpt-x is not available"));
        assert!(!protocol_failure("You have hit your usage limit"));
        assert!(!protocol_failure("the agent was stopped"));
        assert!(!protocol_failure("claude exited"));
        assert!(!protocol_failure(
            "CLI crashed (exit code 41) before the turn ended:\nPlease set an Auth method or API key"
        ));
        assert!(!protocol_failure("Authentication required: sign in first"));
    }

    #[test]
    fn a_witness_records_only_real_output_and_protocol_failures() {
        let runs = Arc::new(CliRuns::in_memory());
        let mut witness = Witness::new(runs.clone(), "claude".into(), "/w".into(), "2.0.0".into());
        let plain = |kind| SessionEvent { kind, raw: None };
        assert_eq!(
            witness.observe(&plain(SessionEventKind::Started {
                session_id: "s".into()
            })),
            None
        );
        assert_eq!(
            witness.observe(&plain(SessionEventKind::Error {
                message: "429 rate limit".into()
            })),
            None
        );
        // Even raw Error events from the CLI must never mark a version `known_good`.
        let parsed_err = SessionEvent::with_raw(
            SessionEventKind::Error {
                message: "Please run /login".into(),
            },
            serde_json::json!({}),
        );
        assert_eq!(witness.observe(&parsed_err), None);
        assert_eq!(
            runs.standing("claude", "/w", "2.0.0", false).status,
            "untried"
        );

        let reply = SessionEvent::with_raw(
            SessionEventKind::Output {
                stream: crossagents_core::OutputStream::Text,
                text: "OK".into(),
            },
            serde_json::json!({}),
        );
        assert_eq!(witness.observe(&reply), Some(true));
        assert_eq!(witness.observe(&reply), None);
        assert_eq!(
            runs.standing("claude", "/w", "2.0.0", false).status,
            "known_good"
        );

        let mut broken = Witness::new(runs.clone(), "claude".into(), "/w".into(), "2.1.0".into());
        assert_eq!(
            broken.observe(&plain(SessionEventKind::Error {
                message: "claude crashed (exit code 2) before the turn ended".into()
            })),
            Some(false)
        );
        let standing = runs.standing("claude", "/w", "2.1.0", false);
        assert_eq!(standing.status, "protocol_failed");
        assert_eq!(standing.last_good_version.as_deref(), Some("2.0.0"));
    }

    #[test]
    fn clear_auth_required_drops_only_auth_errors_for_matching_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let runs = CliRuns::load(dir.path().join("cli-runs.json"));
        runs.record_self_check(
            "qoder",
            "/usr/local/bin/qodercli",
            "1.1.101",
            "auth_required",
            Some("Not logged in"),
            Some(150),
        );
        runs.record_self_check(
            "qoder",
            "/usr/local/bin/qodercli",
            "1.1.100",
            "ok",
            None,
            Some(900),
        );
        runs.record_self_check(
            "claude",
            "/usr/local/bin/claude",
            "2.1.332",
            "auth_required",
            Some("Not logged in"),
            Some(120),
        );

        assert!(runs.clear_auth_required("qoder"));
        assert!(!runs.clear_auth_required("qoder"));
        assert!(
            runs.standing("qoder", "/usr/local/bin/qodercli", "1.1.101", false)
                .self_check
                .is_none()
        );
        assert_eq!(
            runs.standing("qoder", "/usr/local/bin/qodercli", "1.1.100", false)
                .self_check
                .unwrap()
                .status,
            "ok"
        );
        assert_eq!(
            runs.standing("claude", "/usr/local/bin/claude", "2.1.332", false)
                .self_check
                .unwrap()
                .status,
            "auth_required"
        );
    }
}
