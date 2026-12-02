use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::ids::AgentId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Stopped,
    Starting,
    Idle,
    Running,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Agent {
    /// Stable and opaque: everything the hub stores or routes refers to the agent by it.
    pub id: AgentId,
    /// What people and teammates call it, e.g. "Luna"; unique (ignoring case) and renamable,
    /// see [`validate_agent_name`]. Tools take it and resolve it to the id at once.
    pub name: String,
    /// Whether a person chose the name or the hub made it up (and it is there to be renamed).
    #[serde(default)]
    pub name_source: NameSource,
    /// Plugin that runs this agent, e.g. `"claude"`.
    pub plugin: String,
    /// `None` means the plugin's default driver.
    pub driver: Option<String>,
    pub model: Option<String>,
    /// The workspace the agent belongs to: where it lives between
    /// executions, and what the sidebar groups it under.
    pub home: PathBuf,
    /// Where it works now: its home, or the worktree of the task it is executing.
    pub cwd: PathBuf,
    /// Plugin-private settings; core never interprets them.
    pub config: serde_json::Value,
    pub status: AgentStatus,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
    /// A conversation's title (chat mode), what lists show it by; not the agent's name.
    #[serde(default)]
    pub topic: Option<String>,
    /// Set while the conversation is archived: out of the lists and stopped, every
    /// transcript kept; restoring clears it.
    #[serde(default)]
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NameSource {
    /// Given by a person or the agent that recruited it.
    #[default]
    Chosen,
    /// Made up by the hub (see [`crate::names`]); clients offer to rename it.
    Generated,
}

/// `config` key saying why the agent's next session cannot carry on its conversation (its
/// driver resumes only in the directory the session ran in, and that went with a deleted
/// run): the hub opens a new session and says so instead of resuming somewhere else
pub const CONTEXT_LOST: &str = "context_lost";

impl Agent {
    /// Its workspace: where it lives between executions.
    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    /// Why its next session cannot carry on its conversation ([`CONTEXT_LOST`]).
    pub fn context_lost(&self) -> Option<&str> {
        self.config.get(CONTEXT_LOST).and_then(|v| v.as_str())
    }

    /// Who the agent is, said at the top of its instructions: its name (so it does not
    /// introduce itself as the vendor's assistant) and the model it runs on.
    pub fn identity(&self) -> String {
        let model = self.model.as_deref().unwrap_or("its default model");
        format!(
            "You are {name}, an agent in CrossAgents running on {model} ({plugin}). People and teammates call you {name}; refer to teammates by their names, not by their models.",
            name = self.name,
            plugin = self.plugin,
        )
    }
}

/// Ids people type that end up in paths and environment variables (account ids, plugin
/// names): lowercase ASCII letters, digits, `_` and `-`, starting with a letter, at most 32.
pub fn validate_slug(slug: &str) -> Result<(), CoreError> {
    let mut chars = slug.chars();
    let valid = slug.len() <= 32
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(CoreError::InvalidName(format!(
            "{slug:?}: use lowercase letters, digits, - and _, starting with a letter (at most 32)"
        )))
    }
}

/// Agent names are what people read and what teammates address (`agent_send(to = "Luna")`):
/// 1–32 characters of letters (any script), digits, spaces, `-`, `_` and `.`, starting with a
/// letter, no doubled or outer spaces, and never something that reads as an id.
pub fn validate_agent_name(name: &str) -> Result<(), CoreError> {
    let count = name.chars().count();
    let valid = (1..=32).contains(&count)
        && name.trim() == name
        && !name.contains("  ")
        && name.chars().next().is_some_and(char::is_alphabetic)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        && name.parse::<uuid::Uuid>().is_err();
    if valid {
        Ok(())
    } else {
        Err(CoreError::InvalidName(format!(
            "{name:?}: use 1–32 letters, digits, spaces, - _ or ., starting with a letter"
        )))
    }
}
