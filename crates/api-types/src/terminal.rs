use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Visibility and ownership tier of a hub terminal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TerminalTier {
    /// Interactive shell opened by the user in the GUI (default).
    #[default]
    User,
    /// Managed terminal owned by an agent or run for long-running commands.
    Agent,
    /// Hidden infrastructure/driver host terminal.
    System,
}

/// A terminal on the hub's machine (`GET /v1/terminals`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TerminalInfo {
    pub id: String,
    /// Visibility and ownership tier (`user`, `agent`, `system`).
    #[serde(default)]
    pub tier: TerminalTier,
    /// Agent id that owns this terminal, for `agent` / `system` tiers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner_agent: Option<String>,
    /// What the client grouped it under when creating it; the hub only keeps this.
    pub project: Option<String>,
    pub cwd: String,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at: DateTime<Utc>,
    /// The shell finished; the output stays readable until the terminal is closed.
    pub exited: bool,
    pub exit_code: Option<i32>,
    /// Connections reading its output now.
    pub connections: u32,
    /// Which node it runs on; `None` is the hub's own machine, the only one yet.
    pub node: Option<String>,
}

/// `GET /v1/terminals`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListTerminalsResponse {
    pub terminals: Vec<TerminalInfo>,
}

/// `POST /v1/terminals`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateTerminalRequest {
    pub cwd: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub tier: Option<TerminalTier>,
    #[serde(default)]
    #[ts(optional)]
    pub owner_agent: Option<String>,
    pub cols: u16,
    pub rows: u16,
    /// Reserved for cross-node terminals: anything but none is refused for now.
    #[serde(default)]
    pub node: Option<String>,
}

/// `POST /v1/terminals/{id}/input`: one batch of keystrokes. `seq` rises per connection; a batch
/// whose `seq` was already typed is not typed again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TerminalInputRequest {
    pub connection: String,
    pub seq: u32,
    pub data: String,
}

/// The newest batch typed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TerminalInputResponse {
    pub acked: u32,
}

/// `POST /v1/terminals/{id}/resize`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TerminalResizeRequest {
    pub connection: String,
    pub cols: u16,
    pub rows: u16,
}

/// `POST /v1/terminals/{id}/takeover`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TerminalTakeoverRequest {
    pub connection: String,
}

/// What `GET /v1/terminals/{id}/output` streams, one per SSE event. `data` is base64: output
/// comes in chunks that can end inside a UTF-8 character.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum TerminalFrame {
    /// Clear the terminal, then write this: the screen now. First on every connection, and again
    /// if a connection falls behind.
    Snapshot {
        data: String,
        cols: u16,
        rows: u16,
    },
    Output {
        data: String,
    },
    /// This connection types from now on; every other only watches.
    Writer {
        connection: String,
    },
    /// The shell finished, and this stream ends here.
    Exit {
        code: Option<i32>,
    },
}
