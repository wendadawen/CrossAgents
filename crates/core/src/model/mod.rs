//! Domain model.

mod agent;
mod continuation;
mod run;
mod task;

pub use agent::{
    Agent, AgentStatus, CONTEXT_LOST, NameSource, validate_agent_name, validate_slug,
};
pub use continuation::{ContinuationState, Health, RunRecord};
pub use run::{
    ChecksState, HistoryTask, LandMode, Landing, LeadPlace, Retention, Run, RunConfig, RunHistory,
    RunMode, RunStatus, Work, WorkspaceOwner, WorkspaceVcs,
};
pub use task::{
    CheckResult, FindingAnswer, FindingStatus, PassedChecks, PlannedTask, ReviewFinding,
    ReviewSeverity, ReviewVerdict, Scope, Task, TaskReport, TaskRun, TaskRunOutcome, TaskSpec,
};

#[cfg(test)]
mod tests;
