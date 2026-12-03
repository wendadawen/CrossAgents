use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::AgentId;

/// Persisted supervisor checkpoint. Attempts are reserved before delivery, so a crash
/// cannot replay a reserved wakeup. A lost delivery consumes an attempt conservatively.
/// The `waiting_user` phase persists the instruction to keep the round open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ContinuationState {
    pub owner: AgentId,
    pub phase: String,
    pub next_step: String,
    pub attempts: u32,
    pub next_at: Option<DateTime<Utc>>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub delivery_error: Option<String>,
    /// The person was told that the attempts ran out. Kept in the run record, so the
    /// check that repeats every few seconds, and a restarted hub reading this record,
    /// both see that the notice was already made. Cleared when the run is re-armed below
    /// the cap (attempts reset), so a later exhaustion tells them again.
    #[serde(default, skip_serializing_if = "is_false")]
    pub exhausted_notified: bool,
    /// The person was told that a wakeup could not be delivered. One notice per run of
    /// consecutive failures; cleared once a delivery succeeds, so the next failure after
    /// that is a new fact worth one notice. Persisted for the same reason as above.
    #[serde(default, skip_serializing_if = "is_false")]
    pub delivery_error_notified: bool,
    /// What the wakeups have done lately. The automation breaker pauses the continuation when
    /// it ran at least 50 times in 7 days and failed 90% of them
    ///; a paused run is not woken again.
    #[serde(default, skip_serializing_if = "Health::is_empty")]
    pub health: Health,
}

impl ContinuationState {
    const WAITING_USER: &'static str = "waiting_user";

    pub fn new(owner: AgentId) -> Self {
        Self {
            owner,
            phase: String::new(),
            next_step: String::new(),
            attempts: 0,
            next_at: None,
            last_attempt_at: None,
            delivery_error: None,
            exhausted_notified: false,
            delivery_error_notified: false,
            health: Health::default(),
        }
    }

    /// An explicit instruction to keep the round open, independent of the wakeup policy.
    pub fn is_waiting_for_user(&self) -> bool {
        self.phase == Self::WAITING_USER
    }

    pub fn wait_for_user(&mut self, reason: String) {
        self.phase = Self::WAITING_USER.into();
        self.next_step = reason;
        self.next_at = None;
    }
}

/// One run of an automation: when, and whether it did what it was for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunRecord {
    pub at: DateTime<Utc>,
    pub ok: bool,
}

/// What an automation (a repeating rule, a run's continuation) has done lately, and whether it
/// paused itself. Kept in the rule's or the run's own record, so a restarted hub reads the same
/// counts instead of forgetting them. Counting, and the trip itself, live in the orchestrator's
/// breaker; this is only the record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Health {
    /// One entry per run inside the window; older ones are pruned as it is written.
    #[serde(default)]
    pub runs: Vec<RunRecord>,
    /// Set when the automation stopped itself; it stays paused until a person clears it.
    #[serde(default)]
    pub paused_at: Option<DateTime<Utc>>,
    /// Why it paused, for the note the person gets.
    #[serde(default)]
    pub pause_reason: Option<String>,
}

impl Health {
    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Nothing has run and nothing is paused: the field stays out of the record.
    fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.paused_at.is_none()
    }

    /// Stops the automation, with the reason the person is told.
    pub fn pause(&mut self, now: DateTime<Utc>, reason: String) {
        if self.paused_at.is_none() {
            self.paused_at = Some(now);
            self.pause_reason = Some(reason);
        }
    }
}

/// Keeps a `false` flag out of the run JSON: clients see the field as optional.
fn is_false(value: &bool) -> bool {
    !*value
}
