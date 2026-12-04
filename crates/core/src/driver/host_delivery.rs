//! Evidence for the boundary between the runtime host and the native driver.
//!
//! Host sequence numbers identify transport frames, never vendor tool executions or
//! translated Hub events. A native driver's byte stream can translate one line into
//! zero or many events (or a protocol reply), and does not carry this cursor onward.

use crate::CoreError;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One physical host incarnation. Adoption retains this identity; reopening a process
/// creates another one, even when it serves the same vendor or Hub session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HostSource {
    pub id: String,
    pub started_at: DateTime<Utc>,
}

/// A transport sequence within one physical source, independent of EventBus sequence.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HostCursor {
    pub source: HostSource,
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostReceiptKind {
    /// An opaque frame was durably claimed before its one delivery attempt. The Hub
    /// may have stopped before the driver received it or committed its derived events.
    DeliveryUnknown,
    /// The host discarded unacknowledged frames from its bounded replay buffer.
    ReplayEvicted,
    /// The host had already received an ACK, but this Hub has no durable evidence.
    PriorAckUnknown,
    /// The host did not report its replay bounds, so we cannot explain the gap.
    ReplayUnknown,
    /// Reading a native stream failed before its end (stdout or stderr).
    SourceReadUnknown,
    /// The process exited while descendants still held its output pipes open.
    DrainUnknown,
}

/// Inclusive range within a single source. A receipt contains no vendor payload,
/// credentials, or claim that a particular EventBus event was committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostReceipt {
    pub source: HostSource,
    pub first: u64,
    pub last: u64,
    pub kind: HostReceiptKind,
}

/// An observation gap whose ending cursor cannot be established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostUnknownBoundaryKind {
    /// An older host did not report what it retained or previously acknowledged.
    ReplayWindowUnknown,
    /// The connection ended without an Exit frame; the host may still be running.
    ConnectionLost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostUnknownBoundary {
    pub source: HostSource,
    /// Durable receipt frontier at the time of observation. Zero means none.
    pub frontier: u64,
    pub kind: HostUnknownBoundaryKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCommit {
    /// This receipt was committed by this operation.
    Recorded,
    /// This range is already covered by durable evidence. Do not deliver it again.
    PreviouslyRecorded,
}

/// The Hub owns the durable journal. Successful receipts allow an ACK of the transport
/// range, with the documented evidence only. Implementations must serialize claims per
/// source, reject holes, and return success only after durable storage has committed.
#[async_trait]
pub trait HostCommitJournal: Send + Sync {
    async fn frontier(&self, source: &HostSource) -> Result<u64, CoreError>;
    async fn commit(&self, receipt: &HostReceipt) -> Result<HostCommit, CoreError>;
    /// Persist that this already claimed stdout frame was received again and withheld
    /// because its previous EventBus delivery outcome cannot be established.
    async fn record_suppressed_replay(&self, cursor: &HostCursor) -> Result<(), CoreError>;
    /// Record the absence of a knowable end cursor, without advancing the ACK frontier.
    async fn record_unknown_boundary(
        &self,
        boundary: &HostUnknownBoundary,
    ) -> Result<(), CoreError>;
}
