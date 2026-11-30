//! Segments: a teammate is one person with one conversation, and a task is a stretch of its
//! life ("队员就是一个人、一个对话"). The hub does not start an execution session of the
//! teammate for a task: the teammate itself moves into the task's worktree, in a new CLI
//! session (or the one it has now), works there until the task ends, and goes home with its
//! own conversation, model and account as they were.

use serde::{Deserialize, Serialize};

/// `config` key of an agent in a segment: what it goes back to ([`SegmentHome`]). Set when
/// the segment begins, removed when the agent is sent home.
pub const SEGMENT_HOME: &str = "segment_home";

/// `config` key marking that the agent's next session starts clean, whatever it ran before
/// (a new round's lead, a new segment). Dropped once the session is open.
pub const NEW_SESSION: &str = "new_session";

/// `config` key asking the agent's next session to resume this CLI session id instead of the
/// last one it started. Dropped once the session is open.
pub const RESUME_SESSION: &str = "resume_session";

/// Where a segment gets its CLI session from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SegmentSession {
    /// A new CLI session with a clean context: what an execution session used to start with.
    #[default]
    New,
    /// The conversation the teammate has now, moved into the worktree (docs/tasks/S1.md
    /// §3.3). Failing to resume it there is an error, never a new session.
    Keep,
    /// A session this teammate had on the task before (its CLI session id): a rework, an
    /// answer or a reminder rejoins the task's segment. Failing to is an error.
    Resume(String),
}

/// How a segment starts, besides where: what the teammate runs on during it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SegmentPlan {
    pub session: SegmentSession,
    /// The model for this segment only (the person's pick for the task); `None`: its own.
    pub model: Option<String>,
    /// The reasoning effort for this segment only.
    pub effort: Option<String>,
    /// The account for this segment only (quota moved it to another login of the same
    /// vendor); `None`: its own.
    pub account: Option<String>,
}

impl SegmentPlan {
    pub fn new(session: SegmentSession) -> Self {
        Self {
            session,
            ..Self::default()
        }
    }

    /// Whether the segment changes what the teammate runs on.
    pub fn overrides_setup(&self) -> bool {
        self.model.is_some() || self.effort.is_some() || self.account.is_some()
    }
}

/// What an agent in a segment goes back to when the segment ends, kept in its `config`
/// ([`SEGMENT_HOME`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SegmentHome {
    /// The segment has a CLI session of its own, so the teammate's own conversation has to
    /// be put back at the end (`session`). False when it took its own conversation along.
    #[serde(default)]
    pub own_session: bool,
    /// The teammate's own conversation before the segment: resumed when it ends. `None`
    /// (with `own_session`): it had none, and its next session starts clean.
    #[serde(default)]
    pub session: Option<String>,
    /// The segment runs on another model than the teammate's own: `model` is put back.
    /// Without it the teammate's model is left as it is at the end (the lead may have moved
    /// it during the segment).
    #[serde(default)]
    pub model_set: bool,
    #[serde(default)]
    pub model: Option<String>,
    /// Likewise for the reasoning effort.
    #[serde(default)]
    pub effort_set: bool,
    #[serde(default)]
    pub effort: Option<String>,
    /// Likewise for the account.
    #[serde(default)]
    pub account_set: bool,
    #[serde(default)]
    pub account: Option<String>,
}
