//! A session's conversation, rebuilt from its events (`GET /v1/agents/{key}/transcript`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use crossagents_api_types::{
    AgentExit, MessageReceipt, TimelineEntry, ToolCallDetailResponse, ToolDetailTarget,
    TranscriptItem, TranscriptTurn, TranscriptUsage,
};
use crossagents_core::tool_lifecycle::ApprovalKey;
use crossagents_core::{AgentId, MessageId};

mod cache;
mod fold;
mod page;
mod timeline;
mod tool_calls;

pub(crate) use cache::{FoldCache, FoldSlot};
pub(crate) use timeline::apply_round_places;

/// Folds an agent's events, oldest first, into a single chronological timeline.
#[derive(Debug, Default)]
pub(crate) struct Fold {
    pub entries: Vec<TimelineEntry>,
    pub messages: HashMap<MessageId, MessageReceipt>,
    execution_indices: HashMap<MessageId, usize>,
    approval_indices: HashMap<ApprovalKey, usize>,
    legacy_call_turn: HashMap<String, MessageId>,
    pub usage: Option<TranscriptUsage>,
    pub last_seq: u64,
    /// Each turn's latest unified diff; the transcript carries only its stat.
    pub diffs: HashMap<MessageId, String>,
    /// `agent.exited` was just folded; the `agent.error` emitted right after it carries the
    /// same message and attaches this exit metadata onto the timeline notice.
    pending_exit: Option<(AgentExit, String)>,
    /// Steers whose read came before their `agent.steered` (the driver reports the read and
    /// the runtime publishes the steer): the item starts out read.
    read_early: HashMap<MessageId, DateTime<Utc>>,
    steered: HashSet<MessageId>,
    /// The turn the agent is actively running right now.
    current: Option<MessageId>,
    lifecycle: timeline::LifecycleState,
}

impl Fold {
    pub(crate) fn for_agent(agent: AgentId) -> Self {
        Self {
            lifecycle: timeline::LifecycleState::for_agent(agent),
            ..Self::default()
        }
    }

    /// Iterates over all turns in chronological order.
    pub(crate) fn turns(&self) -> impl DoubleEndedIterator<Item = &TranscriptTurn> {
        self.entries.iter().filter_map(TimelineEntry::as_turn)
    }

    /// Full tool payload and the same identity and lifecycle used by the transcript page.
    pub(crate) fn tool_call(&self, target: &ToolDetailTarget) -> Option<ToolCallDetailResponse> {
        if !self.lifecycle.matches_agent(target.agent_id()) {
            return None;
        }
        let message_id = target.message_id();
        let index = *self.execution_indices.get(&message_id)?;
        let mut matches = self
            .entries
            .get(index)?
            .as_turn()?
            .items
            .iter()
            .filter(|item| match (target, item) {
                (
                    ToolDetailTarget::Key { key },
                    TranscriptItem::ToolCall {
                        key: Some(actual),
                        tool_call_id,
                        ..
                    },
                ) => actual == key && tool_call_id == &key.vendor_call_id,
                (
                    ToolDetailTarget::Legacy { tool_call_id: requested, .. },
                    TranscriptItem::ToolCall {
                        key: None,
                        tool_call_id,
                        ..
                    },
                ) => tool_call_id == requested,
                _ => false,
            });
        let TranscriptItem::ToolCall {
            tool_call_id,
            key,
            lifecycle,
            output,
            detail,
            ..
        } = matches.next()?
        else {
            return None;
        };
        if matches.next().is_some() {
            return None;
        }
        Some(ToolCallDetailResponse {
            message_id,
            tool_call_id: tool_call_id.clone(),
            key: key.clone(),
            lifecycle: *lifecycle,
            output: output.clone(),
            detail: detail.clone(),
        })
    }

    /// Roughly how many bytes the fold holds: what the cache counts against its budget.
    pub(crate) fn approx_bytes(&self) -> usize {
        let item = |item: &TranscriptItem| -> usize {
            64 + match item {
                TranscriptItem::Output { text, .. } => text.len(),
                TranscriptItem::ToolCall {
                    title,
                    output,
                    detail,
                    ..
                } => {
                    title.len()
                        + output.as_ref().map_or(0, String::len)
                        + detail.as_ref().map_or(0, |d| {
                            d.command.as_ref().map_or(0, String::len)
                                + d.output.as_ref().map_or(0, String::len)
                                + d.result.as_ref().map_or(0, String::len)
                                + d.error.as_ref().map_or(0, String::len)
                                + d.arguments.as_ref().map_or(0, String::len)
                                + d.changes.len() * 256
                        })
                }
                TranscriptItem::Steer { text, .. } => text.len(),
                TranscriptItem::Warning { message } | TranscriptItem::Error { message } => {
                    message.len()
                }
                TranscriptItem::Permission { title, .. } => title.len(),
            }
        };
        self.entries
            .iter()
            .map(|entry| match entry {
                TimelineEntry::Turn(t) => 256 + t.items.iter().map(item).sum::<usize>(),
                other => timeline::non_turn_approx_bytes(other),
            })
            .sum::<usize>()
            + self.messages.values().map(|m| 256 + m.input.len()).sum::<usize>()
            + self.diffs.values().map(String::len).sum::<usize>()
    }
}

/// A usage report folded into the last one. A driver that does not
/// know the context window yet says `size` 0 (Claude learns it only from the turn's result):
/// that keeps the window already known instead of emptying the ring until the turn ends. A
/// report with neither figure only carries tokens and cost. The breakdown (`parts`) arrives
/// after the turn; the last one is kept until then.
pub(super) fn merge_usage(
    prev: Option<TranscriptUsage>,
    used: u64,
    size: u64,
    cost_usd: Option<f64>,
    tokens: Option<crossagents_core::TokenUsage>,
) -> TranscriptUsage {
    let (prev_used, prev_size, parts) = prev
        .map(|u| (u.used, u.size, u.parts))
        .unwrap_or((0, 0, None));
    let empty = used == 0 && size == 0;
    TranscriptUsage {
        used: if empty { prev_used } else { used },
        size: if size == 0 { prev_size } else { size },
        cost_usd,
        tokens,
        parts,
    }
}

#[cfg(test)]
mod tests;
