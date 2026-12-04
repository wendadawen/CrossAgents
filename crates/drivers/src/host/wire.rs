//! What the hub and a runtime host say to each other: one JSON object per line over a
//! loopback TCP connection. The host numbers what it sends (`seq`) and retains a bounded
//! suffix until it gets a durable receipt acknowledgement. The reply to Hello declares
//! the retained range, so a reconnect can distinguish replay from an observation gap.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Sent by the hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(crate) enum ToHost {
    /// First line of every connection.
    Hello { id: String, token: String },
    /// A line for the agent's stdin.
    In { line: String },
    /// Everything through `seq` has durable transport receipt or explicit gap evidence.
    /// This does not assert a successful EventBus publication.
    Ack {
        seq: u64,
        /// A legacy acknowledgement did not distinguish receipt from durable evidence.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<AckEvidence>,
    },
    /// Closes the agent's stdin (how Claude Code is asked to finish).
    CloseStdin,
    /// Stops the agent's process tree.
    Kill,
}

/// The current opaque native route can only acknowledge persisted uncertainty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AckEvidence {
    DurableUnknown,
}

/// Sent by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(crate) enum FromHost {
    /// Answers [`ToHost::Hello`]; frames not yet acknowledged follow.
    Hello {
        child_pid: Option<u32>,
        /// Legacy hosts do not report their retention boundary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay: Option<ReplayWindow>,
    },
    /// The hello was not accepted (wrong id or token).
    Refused { reason: String },
    /// A line the agent wrote to stdout.
    Out { seq: u64, line: String },
    /// A line the agent wrote to stderr.
    Err { seq: u64, line: String },
    /// The host could not observe a complete output stream. No raw content is available.
    Gap { seq: u64, reason: SourceGap },
    /// The agent's process ended; nothing follows.
    Exit {
        seq: u64,
        code: Option<i32>,
        /// Ended by a [`ToHost::Kill`].
        killed: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceGap {
    ReadFault,
    DrainIncomplete,
}

/// Snapshot at attachment, before any replay frames are sent. Sequence numbers
/// belong to this host process, including stdout, stderr and exit frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReplayWindow {
    pub acknowledged: u64,
    /// `last + 1` when no frame remains.
    pub first_retained: u64,
    pub last: u64,
}

impl FromHost {
    pub(crate) fn seq(&self) -> Option<u64> {
        match self {
            Self::Out { seq, .. }
            | Self::Err { seq, .. }
            | Self::Gap { seq, .. }
            | Self::Exit { seq, .. } => Some(*seq),
            Self::Hello { .. } | Self::Refused { .. } => None,
        }
    }
}

/// What to run, written by the hub to `<dir>/<id>.spec.json` for the host to read (and
/// delete) at start: it holds the agent's environment, which stays off the command line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HostSpec {
    pub id: String,
    /// Who may take the process over, e.g. `claude-native:claude:<session id>`.
    pub owner: String,
    /// For people: what runs, e.g. `codex app-server`.
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Variables of the host's own environment the agent must not inherit.
    pub env_remove: Vec<String>,
}

/// `<dir>/<id>.json`, written by a running host: how to reach it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRecord {
    pub id: String,
    pub owner: String,
    pub label: String,
    pub host_pid: u32,
    pub child_pid: Option<u32>,
    pub port: u16,
    pub token: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
    /// `windows_job_object`, or `direct:<why not>`.
    pub isolation: String,
    /// The agent's process has ended; the host waits for a hub to read how.
    #[serde(default)]
    pub exited: bool,
    /// The agent could not be started (the host then exits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub(crate) fn encode<T: Serialize>(frame: &T) -> String {
    let mut line = serde_json::to_string(frame).unwrap_or_else(|err| {
        serde_json::json!({ "t": "refused", "reason": format!("frame serialize failed: {err}") })
            .to_string()
    });
    line.push('\n');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let frame = FromHost::Exit {
            seq: 4,
            code: Some(3),
            killed: false,
        };
        let line = encode(&frame);
        assert_eq!(
            line,
            "{\"t\":\"exit\",\"seq\":4,\"code\":3,\"killed\":false}\n"
        );
        assert_eq!(serde_json::from_str::<FromHost>(&line).unwrap(), frame);
        let ack = ToHost::Ack {
            seq: 4,
            evidence: Some(AckEvidence::DurableUnknown),
        };
        assert_eq!(
            encode(&ack),
            "{\"t\":\"ack\",\"seq\":4,\"evidence\":\"durable_unknown\"}\n"
        );
        assert_eq!(
            serde_json::from_str::<ToHost>(r#"{"t":"ack","seq":4}"#).unwrap(),
            ToHost::Ack {
                seq: 4,
                evidence: None
            }
        );
        let hello: ToHost = serde_json::from_str(r#"{"t":"hello","id":"a","token":"b"}"#).unwrap();
        assert_eq!(
            hello,
            ToHost::Hello {
                id: "a".into(),
                token: "b".into()
            }
        );
    }
}
