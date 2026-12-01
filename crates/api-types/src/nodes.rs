use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::default_true;

// Remote nodes (cross-platform remote execution & file operations)

/// Summary of one CLI plugin reported by a connected node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodePluginInfo {
    pub name: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub driver: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub efforts_by_model: std::collections::BTreeMap<String, Vec<String>>,
}

/// One machine connected to the hub (either the built-in `"local"` machine or a remote
/// `crossagents node run` agent).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemoteNodeInfo {
    pub id: String,
    pub name: String,
    /// `windows`, `macos`, `linux`, etc.
    pub os: String,
    /// `x86_64`, `aarch64`, etc.
    pub arch: String,
    pub hostname: String,
    /// Default command shell on this node (`powershell`, `zsh`, `bash`, `sh`).
    pub shell: String,
    /// Default working directory on this node.
    pub default_cwd: String,
    /// Directory where standalone chats live on this node, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chats_dir: Option<String>,
    pub version: String,
    pub connected_at: DateTime<Utc>,
    /// True for the hub's own machine.
    pub local: bool,
    /// Whether the node currently has an active connection to the hub.
    #[serde(default = "default_true")]
    pub online: bool,
    /// Plugins reported by this node.
    #[serde(default)]
    pub plugins: Vec<NodePluginInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListNodesResponse {
    pub nodes: Vec<RemoteNodeInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeExecRequest {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cwd: Option<String>,
    /// Maximum seconds to wait before terminating the command (default 60, max 120).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeExecResponse {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeReadFileRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeReadFileResponse {
    pub path: String,
    pub content: String,
    pub total_lines: u32,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeWriteFileRequest {
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub create_dirs: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeWriteFileResponse {
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeEditFileRequest {
    pub path: String,
    pub target: String,
    pub replacement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replace_all: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeEditFileResponse {
    pub path: String,
    pub replacements: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeListFilesRequest {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_entries: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeFileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeListFilesResponse {
    pub path: String,
    pub entries: Vec<NodeFileEntry>,
    pub truncated: bool,
}

/// One subdirectory returned by `GET /v1/nodes/{node}/dirs`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeDirEntry {
    pub name: String,
    pub path: String,
}

/// `GET /v1/nodes/{node}/dirs` (read): browse folders on either the hub machine (`local`) or a
/// connected remote execution node, so any GUI can pick a workspace folder without typing paths.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeDirsResponse {
    pub node: String,
    pub os: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<String>,
    pub dirs: Vec<NodeDirEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeSearchFilesRequest {
    #[serde(default)]
    pub path: String,
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_matches: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeSearchMatch {
    pub path: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeSearchFilesResponse {
    pub path: String,
    pub matches: Vec<NodeSearchMatch>,
    pub truncated: bool,
}

/// Wire frame pushed from the hub to a connected remote node over `GET /v1/node/stream`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRpcCall {
    pub call_id: String,
    pub op: NodeRpcOp,
}

/// Request to read a chunk of a media/document file from a remote node (confined to `cwd` or temp).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeReadMediaRequest {
    pub cwd: String,
    pub path: String,
    #[serde(default)]
    pub offset: Option<u64>,
    #[serde(default)]
    pub limit: Option<u64>,
}

/// Remote operation executed by a connected node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeRpcOp {
    Exec(NodeExecRequest),
    ReadFile(NodeReadFileRequest),
    ReadMedia(NodeReadMediaRequest),
    WriteFile(NodeWriteFileRequest),
    EditFile(NodeEditFileRequest),
    ListFiles(NodeListFilesRequest),
    SearchFiles(NodeSearchFilesRequest),
}

/// Result posted by a remote node to `POST /v1/node/results/{call_id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRpcReply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
