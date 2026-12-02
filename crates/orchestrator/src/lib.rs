//! Multi-agent orchestration: the fixed pipeline, collaboration tools, workspaces and
//! verification. Depends only on `crossagents-core`; the hub plugs
//! in agents through [`AgentHost`].

mod apply;
pub mod approval;
mod attempts;
pub mod breaker;
mod brief;
pub mod browser;
mod claims;
mod continuation;
mod delete;
mod dirlock;
mod engine;
pub mod files;
pub mod gitview;
pub mod graph;
mod handoff;
mod history;
mod host;
mod human;
mod inplace;
mod landing;
mod machine;
pub mod messaging;
mod notes;
mod plan;
mod presets;
mod project;
pub mod protocol;
mod quota;
pub mod relations;
mod review;
mod rework;
pub mod risk;
mod running;
mod screenshot;
mod segments;
mod sessions;
mod setup;
mod snapshot;
mod stage;
mod tasks;
mod team;
mod tools;
mod verify;
pub mod watch;
mod work;
pub mod workspace;

pub use claims::Execution;
pub use delete::{DeleteRun, DeletedRun, DeletedRunAgents};
pub use engine::{
    Approval, DEFAULT_BUILD_CACHE_LIMIT, NewRun, NotReady, Orchestrator, OrchestratorConfig,
    SessionCandidate, TaskOverride,
};
pub use files::{FileError, FilesScope};
pub use gitview::GitError;
pub use graph::{Graph, RefEntry, RefKind};
pub use host::{AgentHost, ExpiringQuota, Route, RouteDecision, RouteMode};
pub use landing::LandOutcome;
pub use review::Changes;
pub use verify::{ShellVerifier, Verifier};
pub use workspace::{GitWorkspaces, InPlaceWorkspaces, WorkspaceProvider};

#[cfg(test)]
mod tests_scheduling;
#[cfg(test)]
mod tests_segments;
#[cfg(test)]
mod tests_verification;
