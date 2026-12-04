//! Reminders and watches an agent sets for itself. The hub never
//! nudges anyone on its own: an agent asks to be woken, and what wakes it goes into its
//! notification digest.
//!
//! A rule is bounded so that it cannot wake its owner forever: a chain of triggers with nobody in between, a burst within an hour, or a long run of
//! failures pauses it, and a waiting rule runs out after a week. The counting lives in the
//! orchestrator; these are its records.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, MessageId, RunId, TaskId};
use crate::model::{Health, Run, RunStatus};

/// How a notice should reach its agent (run note `brief/common`).
///
/// Recording is separate from waking: every notice is kept, and only some classes start a
/// turn on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoticeClass {
    /// Progress already handled. Kept for the next wake; does not start one.
    Silent,
    /// Worth a look, and nothing downstream is waiting on it. Wakes on a quiet interval
    /// after the latest one, or a maximum wait after the earliest, whichever comes first.
    Batch,
    /// Accepting it would unblock a downstream task. Wakes at once.
    Unblock,
    /// Needs a decision: a failure, a question, a reminder, a watch. Wakes at once.
    Decide,
    /// Every task of the run has ended. Wakes at once.
    RunDone,
}

impl NoticeClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Batch => "batch",
            Self::Unblock => "unblock",
            Self::Decide => "decide",
            Self::RunDone => "run_done",
        }
    }

    /// Starts a wake by itself, without waiting out the batch window.
    pub fn wakes_immediately(self) -> bool {
        matches!(self, Self::Unblock | Self::Decide | Self::RunDone)
    }

    /// Listed under "to handle" when several notices are read together. Silent is the
    /// change list that follows.
    pub fn is_action(self) -> bool {
        !matches!(self, Self::Silent)
    }

    /// Order of the "to handle" section: unblock, decide, run done, then batch.
    pub fn action_rank(self) -> u8 {
        match self {
            Self::Unblock => 0,
            Self::Decide => 1,
            Self::RunDone => 2,
            Self::Batch => 3,
            Self::Silent => 4,
        }
    }
}

impl std::str::FromStr for NoticeClass {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "silent" => Ok(Self::Silent),
            "batch" => Ok(Self::Batch),
            "unblock" => Ok(Self::Unblock),
            "decide" => Ok(Self::Decide),
            "run_done" => Ok(Self::RunDone),
            other => Err(format!("unknown notice class {other:?}")),
        }
    }
}

/// One notice waiting to be carried to `agent`. The same `topic` replaces the previous
/// line and class; `first_at` stays so a batch window does not start over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PendingNotice {
    pub agent: AgentId,
    pub topic: String,
    pub line: String,
    pub class: NoticeClass,
    pub first_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Message that currently carries this version. Empty when the row is free to ride a wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried_by: Option<MessageId>,
    /// Automatic wakes of this version that failed or were interrupted. At 2 it stops
    /// starting a turn and only rides the next one.
    #[serde(default)]
    pub wake_tries: u32,
}

/// Identity of one durably reserved continuation wake. Delivery may move the notice
/// between carriers, but only the run's current decision can authorize that version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinuationIntent {
    pub run: RunId,
    pub owner: AgentId,
    pub version: DateTime<Utc>,
}

impl ContinuationIntent {
    pub fn topic(self) -> String {
        format!("continuation:{}", self.run)
    }

    pub fn from_notice(notice: &PendingNotice) -> Option<Self> {
        Some(Self {
            run: notice.topic.strip_prefix("continuation:")?.parse().ok()?,
            owner: notice.agent,
            version: notice.updated_at,
        })
    }

    pub fn is_valid_for(self, run: &Run) -> bool {
        run.id == self.run
            && run.planner == self.owner
            && matches!(run.status, RunStatus::Planning | RunStatus::Running)
            && run.config.policy.continuation.is_some()
            && run.continuation.as_deref().is_some_and(|state| {
                state.owner == self.owner
                    && !state.is_waiting_for_user()
                    && !state.health.is_paused()
                    && state.last_attempt_at == Some(self.version)
            })
    }
}

/// A waiting rule lasts at most this many days before it is woken once and closed.
pub const WAIT_MAX_DAYS: i64 = 7;

/// At most this many reminders, and as many watches, per agent.
pub const MAX_PER_AGENT: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Reminder {
    pub id: String,
    pub owner: AgentId,
    pub due_at: DateTime<Utc>,
    pub note: String,
    #[serde(default)]
    pub task: Option<TaskId>,
    /// Only fire if `task` has not ended by then.
    #[serde(default)]
    pub only_if_open: bool,
    /// The time asked for was beyond the week a wait may last and was cut to it: the wake says
    /// that the thing waited for did not happen.
    #[serde(default)]
    pub wait_expired: bool,
    pub created_at: DateTime<Utc>,
}

/// What a watch follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WatchTarget {
    Task { task_id: TaskId },
    Agent { agent_id: AgentId },
}

/// A change a watch can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WatchOn {
    /// A task finished (merged, passed) or an agent ended a turn normally.
    Done,
    /// A task failed or was cancelled; an agent's turn or process failed.
    Failed,
    /// A task's assignee asked a question.
    Asked,
    /// A task's assignee ended a turn without reporting.
    Stalled,
    /// An agent has nothing left to do.
    Idle,
    /// Any status change.
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Watch {
    pub id: String,
    pub owner: AgentId,
    pub target: WatchTarget,
    pub on: Vec<WatchOn>,
    pub created_at: DateTime<Utc>,
    /// When the wait is over: absent means `created_at` plus `WAIT_MAX_DAYS`. At that moment the
    /// owner is woken once ("the thing you waited for did not happen") and the watch closes.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    /// Triggers in a row with nobody in between. A person speaking to the owner clears it.
    #[serde(default)]
    pub chain: u32,
    /// What this rule has done lately, and whether it paused itself.
    #[serde(default)]
    pub health: Health,
}

impl Watch {
    pub fn wants(&self, what: WatchOn) -> bool {
        self.on.contains(&WatchOn::Any) || self.on.contains(&what)
    }
}
