//! Request, response and error types of the hub's local API.
//!
//! Running `cargo test -p crossagents-api-types` regenerates the TypeScript bindings in
//! `packages/protocol/bindings/` for GUI clients.

use serde::Deserialize;

pub use crossagents_core::{
    Account, AccountStatus, Agent, AgentCommand, AgentCommandKind, AgentId, AgentStatus,
    Capabilities, CheckResult, ClaimRole, ContinuationPolicy, DataSource, DeliveryState,
    DeliveryStatus, Device, DeviceLevel, DeviceOs, DiffSource, DriverKind, Event,
    EventKind, FindingAnswer, FindingStatus, Handoff, HandoffKind, HistoryTask, LeadPlace,
    MessageId, MessageSource, ModelInfo, OutputStream, PlannedTask, QueuedReason, Run, RunHistory,
    RunId, RunPolicy, RunStatus, StopReason, Task, TaskId, TaskStatus, TokenTotals, ToolInfo,
    ToolStatus,
};

/// Handoff cards and how a task's chain of them reads.
pub use crossagents_core::handoff;

mod accounts;
mod agents;
mod devices;
mod errors;
mod files;
mod git;
mod plugins;
mod push;
mod runs;
mod terminal;
pub mod trace;
mod transcript;

pub use accounts::*;
pub use agents::*;
pub use devices::*;
pub use errors::*;
pub use files::*;
pub use git::*;
pub use plugins::*;
pub use push::*;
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

#[cfg(test)]
mod tests;
