//! Request, response and error types of the hub's local API.
//!
//! Running `cargo test -p crossagents-api-types` regenerates the TypeScript bindings in
//! `packages/protocol/bindings/` for GUI clients.

use serde::Deserialize;

pub use crossagents_core::{
    Account, AccountStatus, Agent, AgentCommand, AgentCommandKind, AgentId, AgentProfile,
    AgentStatus, Capabilities, CheckResult, ClaimRole, ContinuationPolicy, DataSource,
    DeliveryState, DeliveryStatus, Device, DeviceKind, DeviceLevel, DeviceOs, DiffSource,
    DriverKind, Event, EventKind, FindingAnswer, FindingStatus, Handoff, HandoffKind, HistoryTask,
    LeadPlace, MessageId, MessageSource, ModelInfo, OutputStream, PlannedTask, QueuedReason, Role,
    Run, RunHistory, RunId, RunPolicy, RunStatus, StopReason, Task, TaskId, TaskStatus,
    TokenTotals, ToolInfo, ToolStatus,
};

/// Handoff cards and how a task's chain of them reads.
pub use crossagents_core::handoff;

mod accounts;
mod agents;
mod devices;
mod errors;
mod files;
mod git;
mod nodes;
mod plugins;
mod runs;
mod terminal;
mod transcript;

pub use accounts::*;
pub use agents::*;
pub use devices::*;
pub use errors::*;
pub use files::*;
pub use git::*;
pub use nodes::*;
pub use plugins::*;
pub use runs::*;
pub use terminal::*;
pub use transcript::*;

/// Tells "the request did not mention this" (`None`) from "the request said null"
/// (`Some(None)`), which a plain `Option<Option<T>>` would read as the same thing.
pub(crate) fn stated<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

pub(crate) fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests;
