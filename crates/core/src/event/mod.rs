//! Events: the record of every change in the system.
//!
//! Clients ignore event types they do not know.

mod kind;
mod types;

pub use kind::EventKind;
pub use types::{
    AccountCandidate, BrowserAgent, CarriedNotice, DeliveryState, DeliveryStatus, DiffSource,
    EVENT_SCHEMA_VERSION, Envelope, Event, EventSink, MessageSource, QueuedReason, RoundNotice,
    RoundSource, ToolOrphanReason,
};

#[cfg(test)]
mod tests;
