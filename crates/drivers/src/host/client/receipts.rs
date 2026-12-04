//! Receipt frontier for a single authenticated host connection.

use std::sync::Arc;

use super::ReplayWindow;
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceipt, HostReceiptKind, HostSource,
    HostUnknownBoundary, HostUnknownBoundaryKind,
};

/// A durable cursor is available only after the journal confirms the range. The
/// delivery disposition is separate: a repeat must never feed the same delta again.
pub(super) struct FrameDelivery {
    pub(super) deliver: bool,
    pub(super) receipt_cursor: Option<HostCursor>,
}

pub(super) struct Receipts {
    source: HostSource,
    journal: Option<Arc<dyn HostCommitJournal>>,
    frontier: u64,
    last_seen: u64,
}

impl Receipts {
    pub(super) async fn open(
        source: HostSource,
        journal: Option<Arc<dyn HostCommitJournal>>,
        replay: Option<ReplayWindow>,
    ) -> Result<Self, String> {
        let frontier = match &journal {
            Some(journal) => journal.frontier(&source).await.map_err(|e| e.to_string())?,
            None => {
                tracing::warn!(host = %source.id, "runtime host has no durable journal; delivery unknown; no ACK");
                0
            }
        };
        let mut receipts = Self {
            source,
            journal,
            frontier,
            last_seen: 0,
        };
        if let Some(window) = replay {
            if window.acknowledged > window.last
                || window.first_retained <= window.acknowledged
                || window.first_retained > window.last.saturating_add(1)
                || receipts.frontier > window.last
            {
                return Err("invalid runtime host replay window".into());
            }
            receipts
                .gap_through(window.acknowledged, HostReceiptKind::PriorAckUnknown)
                .await?;
            receipts
                .gap_through(window.first_retained - 1, HostReceiptKind::ReplayEvicted)
                .await?;
            receipts.last_seen = window.first_retained - 1;
        } else {
            receipts
                .unknown_boundary(HostUnknownBoundaryKind::ReplayWindowUnknown)
                .await?;
        }
        Ok(receipts)
    }

    pub(super) async fn unknown_boundary(
        &self,
        kind: HostUnknownBoundaryKind,
    ) -> Result<(), String> {
        tracing::warn!(host = %self.source.id, frontier = self.frontier, ?kind, "runtime host replay boundary unknown");
        if let Some(journal) = &self.journal {
            journal
                .record_unknown_boundary(&HostUnknownBoundary {
                    source: self.source.clone(),
                    frontier: self.frontier,
                    kind,
                })
                .await
                .map_err(|err| err.to_string())?;
        }
        Ok(())
    }

    pub(super) fn host_id(&self) -> &str {
        &self.source.id
    }

    pub(super) async fn suppress_replay(&self, delivery: &FrameDelivery) -> Result<(), String> {
        if let (Some(journal), Some(cursor)) = (&self.journal, &delivery.receipt_cursor) {
            journal
                .record_suppressed_replay(cursor)
                .await
                .map_err(|err| err.to_string())?;
        }
        Ok(())
    }

    async fn gap_through(&mut self, last: u64, kind: HostReceiptKind) -> Result<(), String> {
        if last <= self.frontier {
            return Ok(());
        }
        let receipt = HostReceipt {
            source: self.source.clone(),
            first: self.frontier + 1,
            last,
            kind,
        };
        if let Some(journal) = &self.journal {
            journal.commit(&receipt).await.map_err(|e| e.to_string())?;
        }
        tracing::warn!(host = %self.source.id, first = receipt.first, last, ?kind, "runtime host event delivery gap");
        self.frontier = last;
        Ok(())
    }

    pub(super) async fn claim(
        &mut self,
        seq: u64,
        kind: HostReceiptKind,
    ) -> Result<FrameDelivery, String> {
        if seq == 0 || seq < self.last_seen {
            return Err("invalid runtime host source cursor".into());
        }
        self.last_seen = seq;
        let mut deliver = seq > self.frontier;
        if deliver {
            self.gap_through(seq - 1, HostReceiptKind::ReplayUnknown)
                .await?;
            let receipt = HostReceipt {
                source: self.source.clone(),
                first: seq,
                last: seq,
                kind,
            };
            if let Some(journal) = &self.journal {
                deliver = journal.commit(&receipt).await.map_err(|e| e.to_string())?
                    == HostCommit::Recorded;
            }
            self.frontier = seq;
        }
        let receipt_cursor = self.journal.as_ref().map(|_| HostCursor {
            source: self.source.clone(),
            seq,
        });
        Ok(FrameDelivery {
            deliver,
            receipt_cursor,
        })
    }
}
