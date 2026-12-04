use crate::ids::{AgentId, MessageId};
use crate::model::Agent;

/// Filters for cross-session full-text search (`Store::search_sessions`).
#[derive(Debug, Clone, Default)]
pub struct SessionSearchQuery {
    pub query: String,
    pub agent: Option<AgentId>,
    pub cwd: Option<String>,
    pub include_archived: bool,
    pub limit: usize,
}

/// One matching message or topic across all stored conversations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionSearchHit {
    pub agent_id: AgentId,
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub cwd: String,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    /// `"user"` | `"assistant"` | `"topic"`
    pub role: String,
    pub snippet: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seq: u64,
}

/// Hub-owned product identity. This is persisted independently of driver configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionDomain {
    Solo,
    Team,
}

/// Persisted identity of a session, including a team session awaiting ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIdentity {
    Solo,
    Team(Option<crate::WorkId>),
}

/// The persistent part of a roster entry, read from one storage snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct RosterSnapshot {
    pub agent: Agent,
    pub identity: SessionIdentity,
    pub last_activity_at: Option<chrono::DateTime<chrono::Utc>>,
}
