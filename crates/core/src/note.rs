//! Shared notes: what a team agreed on, written down where every
//! teammate can read it. `run` notes belong to one run and are left behind with it; `team`
//! notes last across runs. Every write is also an event, so history is never lost.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, RunId, WorkId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoteScope {
    /// This run only.
    #[default]
    Run,
    /// This work group, across its rounds.
    Team,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Note {
    pub scope: NoteScope,
    /// For run notes.
    #[serde(default)]
    pub run_id: Option<RunId>,
    // For work-group notes. A missing owner records a historical note whose author is gone.
    #[serde(default)]
    pub work_id: Option<WorkId>,
    pub key: String,
    pub text: String,
    pub author: AgentId,
    pub updated_at: DateTime<Utc>,
}
