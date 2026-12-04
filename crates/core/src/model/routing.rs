//! Shared account routing decisions for task dispatch.

use chrono::{DateTime, Utc};

use crate::{AccountCandidate, AgentId};

/// Where a task's worker runs, by quota.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Route {
    /// As planned: the teammate, on its own account.
    #[default]
    Same,
    /// The teammate on another account of the same vendor (for a segment in a new session).
    Account { account: String, reason: String },
    /// Another teammate (another vendor, or an account of its own) instead of the planned one.
    Teammate { agent: AgentId, reason: String },
    /// Nothing better is left; it runs as planned. Why, to say so.
    Exhausted { reason: String },
}

/// What a worker is, for the quota it may use before handing over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    /// A new segment, in a new CLI session: an account at 90% of its window already hands
    /// over, so a fresh session never starts on one about to run out.
    Fresh,
    /// A task in rework: its worker keeps the account until 98%, because the vendor's
    /// prompt cache for the earlier attempt lives there and a switch would pay for the
    /// whole conversation again.
    Rework,
}

/// What routing decided for one dispatch, and how it got there.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RouteDecision {
    pub route: Route,
    /// The account the worker runs on, when routing knows it.
    pub chosen: Option<String>,
    /// The same vendor's accounts weighed, best first, each with why it ranks there.
    pub candidates: Vec<AccountCandidate>,
    /// Whether the teammate's own account can still take the work in this mode (a false
    /// here with a move below is why a teammate cannot take a task in its own conversation).
    pub current_usable: bool,
    /// Accounts whose unused quota resets away soon: worth more work now (§2.5).
    pub expiring: Vec<ExpiringQuota>,
}

/// An account window that will be replaced soon with much of it unused.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpiringQuota {
    pub account: String,
    pub provider: String,
    pub window: String,
    /// Percent of the window still unused.
    pub remaining_percent: f64,
    pub resets_at: DateTime<Utc>,
}

impl ExpiringQuota {
    /// One line for the run's lead: dispatch more work while the quota lasts.
    pub fn line(&self) -> String {
        let minutes = (self.resets_at - Utc::now()).num_minutes().max(0);
        format!(
            "{} account {} has {:.0}% of its {} window left and it resets in {}h{}m: dispatch more work there while it lasts.",
            self.provider,
            self.account,
            self.remaining_percent,
            self.window,
            minutes / 60,
            minutes % 60
        )
    }
}
