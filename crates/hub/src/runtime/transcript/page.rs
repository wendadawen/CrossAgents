use std::collections::HashSet;

use chrono::{DateTime, Utc};
use crossagents_api_types::{MessageReceipt, TimelineEntry, TranscriptItem, TranscriptTurn};
use crossagents_core::MessageId;

use super::Fold;

impl Fold {
    /// A page of `self.entries` for progressive loading: `limit` entries with `seq < before_seq`,
    /// or the latest `limit` entries when `before_seq` is `None`.
    /// Only the page is cloned, so a cached fold serves it without being mutated. When `slim`
    /// is true, heavy tool `output`/`detail` payloads in completed turns are omitted and
    /// `has_detail: Some(true)` says a client can fetch them lazily. Returns `(entries, total_entries, has_more)`.
    pub(crate) fn page(
        &self,
        limit: Option<usize>,
        before_seq: Option<u64>,
        slim: bool,
    ) -> (Vec<TimelineEntry>, usize, bool) {
        let total = self.entries.len();
        let end = match before_seq {
            Some(cursor) => self.entries.partition_point(|entry| entry.seq() < cursor),
            None => total,
        };
        let start = match limit {
            Some(n) => end.saturating_sub(n),
            None => 0,
        };
        let mut entries = self.entries[start..end].to_vec();
        if slim {
            for entry in &mut entries {
                // The live turn is still receiving deltas. Its snapshot must contain the
                // complete prefix so clients can continue folding subsequent events.
                if let TimelineEntry::Turn(turn) = entry
                    && turn.completed_at.is_some()
                {
                    for item in &mut turn.items {
                        if let TranscriptItem::ToolCall {
                            output,
                            detail,
                            has_detail,
                            ..
                        } = item
                        {
                            let had = output.is_some() || detail.is_some();
                            *output = None;
                            *detail = None;
                            *has_detail = had.then_some(true);
                        }
                    }
                }
            }
        }
        (entries, total, start > 0)
    }

    /// Canonical receipts referenced by this page and by the independent queue.
    pub(crate) fn page_messages(
        &self,
        entries: &[TimelineEntry],
        pending: &[MessageId],
        active: Option<&TranscriptTurn>,
    ) -> Vec<MessageReceipt> {
        let mut ids: HashSet<_> = pending.iter().copied().collect();
        ids.extend(entries.iter().filter_map(|entry| match entry {
            TimelineEntry::Receipt { message_id, .. } => Some(*message_id),
            TimelineEntry::Turn(turn) => Some(turn.message_id),
            _ => None,
        }));
        ids.extend(active.map(|turn| turn.message_id));
        let mut messages: Vec<_> = ids.iter().filter_map(|id| self.messages.get(id).cloned()).collect();
        messages.sort_by_key(|receipt| receipt.accepted_seq);
        messages
    }

    pub(crate) fn active_outside_page(&self, entries: &[TimelineEntry]) -> Option<TranscriptTurn> {
        let current = self.current?;
        if entries.iter().filter_map(TimelineEntry::as_turn).any(|turn| turn.message_id == current) {
            return None;
        }
        self.execution_indices.get(&current)
            .and_then(|index| self.entries.get(*index))
            .and_then(TimelineEntry::as_turn)
            .cloned()
    }

    pub(crate) fn early_steer_reads(&self) -> Vec<(MessageId, DateTime<Utc>)> {
        let mut reads: Vec<_> = self.read_early.iter().map(|(id, at)| (*id, *at)).collect();
        reads.sort_by_key(|(id, _)| *id);
        reads
    }
}
