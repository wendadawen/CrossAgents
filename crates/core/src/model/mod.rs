//! Domain model.

mod agent;
mod continuation;
mod routing;
mod run;
mod task;

pub use agent::{
    Agent, AgentStatus, CONTEXT_LOST, NameSource, validate_agent_name, validate_slug,
};
pub use continuation::{ContinuationState, Health, RunRecord};
pub use routing::{ExpiringQuota, Route, RouteDecision, RouteMode};
pub use run::{
    ChecksState, HistoryTask, LandMode, Landing, LeadPlace, Retention, RoundPlace, RoundSeat, Run,
    RunConfig, RunDelivery, RunDeliveryState, RunVerification, RunHistory, RunMode, RunStatus, Work, WorkspaceOwner, WorkspaceVcs, round_places,
    seats_of,
};
pub use task::{
    CheckResult, FindingAnswer, FindingStatus, PassedChecks, PlannedTask, ReviewFinding,
    ReviewSeverity, ReviewVerdict, Scope, Task, TaskReport, TaskRun, TaskRunOutcome, TaskSpec, TaskVerification,
};

#[cfg(test)]
mod tests;
