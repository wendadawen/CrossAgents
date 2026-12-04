//! What agents put in front of the person: questions to answer and
//! notes to read. They show in the GUI's 需要你 strip.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, RunId, TaskId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HumanItemKind {
    /// Wants an answer.
    Question,
    /// For reading only.
    Notice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HumanItemStatus {
    Open,
    Answered,
    /// Nobody answered in time; the default answer was used.
    Defaulted,
    /// Read (a notice) or no longer relevant.
    Dismissed,
}

/// A hub action an answer triggers, for questions the hub itself asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HumanAction {
    /// An agent asks to do something dangerous: the first option
    /// allows it, anything else declines.
    Approval,
    /// A conversation proposes doing the work on a branch of its own:
    /// the first option starts a Work with `detail` as its request and `text` as its title.
    Work,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HumanItem {
    pub id: String,
    pub kind: HumanItemKind,
    /// The agent asking or telling.
    pub from: AgentId,
    #[serde(default)]
    pub run_id: Option<RunId>,
    #[serde(default)]
    pub task_id: Option<TaskId>,
    pub text: String,
    /// More than fits in `text`: a proposed Work's request.
    #[serde(default)]
    pub detail: Option<String>,
    /// Suggested answers; the person may also write their own.
    #[serde(default)]
    pub options: Vec<String>,
    /// Used when nobody answers by `timeout_at`.
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub timeout_at: Option<DateTime<Utc>>,
    pub status: HumanItemStatus,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub answered_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub action: Option<HumanAction>,
    pub created_at: DateTime<Utc>,
}

/// The authority's record for one permission request. The optional card is a
/// projection for human decisions; policy decisions do not need a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub receipt: crate::tool_lifecycle::ApprovalReceipt,
    pub card_id: Option<String>,
    pub deadline: Option<DateTime<Utc>>,
    pub kind: String,
    pub title: String,
    /// The guarded vendor request id and optional vendor turn. Retained only
    /// by the authority to reject a replay across transport adoption.
    pub vendor_request: Option<(String, Option<String>)>,
}

/// A newly committed decision and its corresponding card projection. The store
/// returns no settlement for a decision that has already been committed.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalSettlement {
    pub record: ApprovalRecord,
    pub card: Option<HumanItem>,
}
