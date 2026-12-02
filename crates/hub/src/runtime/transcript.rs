//! A session's conversation, rebuilt from its events (`GET /v1/agents/{key}/transcript`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use crossagents_api_types::{
    AgentExit, TimelineEntry, TimelineNoticeLevel, TranscriptItem, TranscriptTurn, TranscriptUsage,
    TurnDiffStat,
};
use crossagents_core::{AgentId, Event, EventKind, MessageId};

/// Folds an agent's events, oldest first, into a single chronological timeline.
#[derive(Debug, Default)]
pub(crate) struct Fold {
    pub entries: Vec<TimelineEntry>,
    pub usage: Option<TranscriptUsage>,
    pub last_seq: u64,
    /// Each turn's latest unified diff; the transcript carries only its stat.
    pub diffs: HashMap<MessageId, String>,
    /// `agent.exited` was just folded; the `agent.error` emitted right after it carries the
    /// same message and attaches this exit metadata onto the timeline notice.
    pending_exit: Option<(AgentExit, String)>,
    /// Steers whose read came before their `agent.steered` (the driver reports the read and
    /// the runtime publishes the steer): the item starts out read.
    read_early: HashSet<MessageId>,
    /// The turn the agent is actively running right now.
    current: Option<MessageId>,
}

impl Fold {
    /// Iterates over all turns in chronological order.
    pub(crate) fn turns(&self) -> impl DoubleEndedIterator<Item = &TranscriptTurn> {
        self.entries.iter().filter_map(TimelineEntry::as_turn)
    }

    /// A page of `self.entries` for progressive loading: `limit` entries with `seq < before_seq`,
    /// or the latest `limit` entries when `before_seq` is `None`.
    /// Only the page is cloned, so a cached fold serves it without being mutated. When `slim`
    /// is true, heavy tool `output`/`detail` payloads are omitted and `has_detail: Some(true)`
    /// says a client can fetch them lazily. Returns `(entries, total_entries, has_more)`.
    pub(crate) fn page(
        &self,
        limit: Option<usize>,
        before_seq: Option<u64>,
        slim: bool,
    ) -> (Vec<TimelineEntry>, usize, bool) {
        let total = self.entries.len();
        let end = match before_seq {
            Some(cursor) => self
                .entries
                .iter()
                .position(|entry| entry.seq() >= cursor)
                .unwrap_or(total),
            None => total,
        };
        let start = match limit {
            Some(n) => end.saturating_sub(n),
            None => 0,
        };
        let mut entries = self.entries[start..end].to_vec();
        if slim {
            for entry in &mut entries {
                if let TimelineEntry::Turn(turn) = entry {
                    for item in &mut turn.items {
                        if let TranscriptItem::ToolCall {
                            output,
                            detail,
                            has_detail,
                            ..
                        } = item
                        {
                            let had = output.as_ref().is_some_and(|s| !s.is_empty())
                                || detail.as_ref().is_some_and(|d| {
                                    d.command.is_some()
                                        || d.output.as_ref().is_some_and(|s| !s.is_empty())
                                        || d.result.as_ref().is_some_and(|s| !s.is_empty())
                                        || d.error.as_ref().is_some_and(|s| !s.is_empty())
                                        || !d.changes.is_empty()
                                });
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

    /// The full `(output, detail)` of a single tool call by id.
    pub(crate) fn tool_call(
        &self,
        target_id: &str,
    ) -> Option<(Option<String>, Option<Box<crossagents_core::ToolDetail>>)> {
        self.turns()
            .rev()
            .flat_map(|turn| turn.items.iter().rev())
            .find_map(|item| match item {
                TranscriptItem::ToolCall {
                    tool_call_id,
                    output,
                    detail,
                    ..
                } if tool_call_id == target_id => Some((output.clone(), detail.clone())),
                _ => None,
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
                TimelineEntry::Turn(t) => {
                    256 + t.input.len() + t.items.iter().map(item).sum::<usize>()
                }
                TimelineEntry::Notice { message, .. } => 128 + message.len(),
                TimelineEntry::ModelSwitch { .. } => 128,
            })
            .sum::<usize>()
            + self.diffs.values().map(String::len).sum::<usize>()
    }

    pub(crate) fn push(&mut self, event: &Event) {
        self.last_seq = self.last_seq.max(event.seq);
        match &event.kind {
            EventKind::AgentInput {
                message_id,
                text,
                from,
                reply_to,
                thread,
                reply_excerpt,
                attachments,
                notices,
                queued_reason,
                ..
            } => {
                // Deduplicate identical message_id so retried/replayed input events never create
                // duplicate turns.
                if self.turn_mut(*message_id).is_some() {
                    return;
                }
                self.entries.push(TimelineEntry::Turn(Box::new(TranscriptTurn {
                    seq: event.seq,
                    message_id: *message_id,
                    input: text.clone(),
                    from: from.clone(),
                    reply_to: *reply_to,
                    thread: *thread,
                    reply_excerpt: reply_excerpt.clone(),
                    sent_at: event.ts,
                    started_at: None,
                    completed_at: None,
                    last_output_at: None,
                    stop_reason: None,
                    items: Vec::new(),
                    diff: None,
                    attachments: attachments.clone(),
                    notices: notices.clone(),
                    queued_reason: *queued_reason,
                    withdrawn: None,
                })));
            }
            EventKind::AgentInputUpdated {
                message_id, text, ..
            } => {
                if let Some(turn) = self.turn_mut(*message_id)
                    && turn.started_at.is_none()
                {
                    turn.input.clone_from(text);
                }
            }
            EventKind::AgentModelChanged {
                model,
                effort,
                from_model,
                from_effort,
                ..
            } => self.entries.push(TimelineEntry::ModelSwitch {
                id: format!("switch-{}", event.seq),
                seq: event.seq,
                at: event.ts,
                model: model.clone(),
                effort: effort.clone(),
                from_model: from_model.clone(),
                from_effort: from_effort.clone(),
            }),
            EventKind::AgentInputWithdrawn { message_id, .. } => {
                if let Some(turn) = self.turn_mut(*message_id)
                    && turn.started_at.is_none()
                {
                    turn.withdrawn = Some(true);
                }
            }
            EventKind::AgentTurnStarted { message_id, .. } => {
                self.current = Some(*message_id);
                if let Some(turn) = self.turn_mut(*message_id) {
                    turn.started_at = Some(event.ts);
                    turn.last_output_at = Some(event.ts);
                }
            }
            EventKind::AgentTurnCompleted {
                message_id,
                stop_reason,
                ..
            } => {
                if self.current == Some(*message_id) {
                    self.current = None;
                }
                if let Some(turn) = self.turn_mut(*message_id) {
                    turn.completed_at = Some(event.ts);
                    turn.stop_reason = Some(*stop_reason);
                }
            }
            EventKind::AgentOutput { stream, text, .. } => {
                if let Some(turn) = self.active_turn_mut() {
                    advance_output_at(turn, event.ts);
                    match turn.items.last_mut() {
                        Some(TranscriptItem::Output {
                            stream: last,
                            text: buf,
                        }) if last == stream => buf.push_str(text),
                        _ => turn.items.push(TranscriptItem::Output {
                            stream: *stream,
                            text: text.clone(),
                        }),
                    }
                }
            }
            EventKind::AgentToolCall {
                tool_call_id,
                title,
                kind,
                status,
                ..
            } => {
                if let Some(turn) = self.active_turn_mut() {
                    advance_output_at(turn, event.ts);
                    turn.items.push(TranscriptItem::ToolCall {
                        tool_call_id: tool_call_id.clone(),
                        title: title.clone(),
                        kind: kind.clone(),
                        status: *status,
                        output: None,
                        detail: None,
                        has_detail: None,
                    });
                }
            }
            EventKind::AgentToolOutput {
                tool_call_id, text, ..
            } => {
                self.update_call(tool_call_id, event.ts, |item| {
                    if let TranscriptItem::ToolCall { output, .. } = item {
                        output.get_or_insert_with(String::new).push_str(text);
                    }
                });
            }
            EventKind::AgentToolDetail {
                tool_call_id,
                detail: new,
                ..
            } => {
                self.update_call(tool_call_id, event.ts, |item| {
                    if let TranscriptItem::ToolCall { detail, .. } = item {
                        *detail = Some(Box::new(new.clone()));
                    }
                });
            }
            EventKind::AgentTurnDiff {
                diff,
                message_id,
                source,
                ..
            } => {
                let target_id = match (*message_id, self.current) {
                    (Some(id), _) | (None, Some(id)) => Some(id),
                    (None, None) => self
                        .turns()
                        .rev()
                        .find(|t| t.started_at.is_some())
                        .map(|t| t.message_id),
                };
                if let Some(target_id) = target_id
                    && let Some(turn) = self.turn_mut(target_id)
                {
                    let stat = TurnDiffStat::from_diff(diff, source.unwrap_or_default());
                    turn.diff = (!stat.files.is_empty()).then_some(stat);
                    self.diffs.insert(target_id, diff.clone());
                }
            }
            EventKind::AgentPermission {
                kind,
                title,
                decision,
                ..
            } => {
                if let Some(turn) = self.running_turn_mut() {
                    turn.items.push(TranscriptItem::Permission {
                        kind: kind.clone(),
                        title: title.clone(),
                        decision: *decision,
                    });
                } else {
                    self.entries.push(TimelineEntry::Notice {
                        id: format!("notice-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        level: TimelineNoticeLevel::Info,
                        message: format!("{title} ({decision:?})"),
                        exit: None,
                    });
                }
            }
            EventKind::AgentWarning { message, .. } => {
                if let Some(turn) = self.running_turn_mut() {
                    turn.items.push(TranscriptItem::Warning {
                        message: message.clone(),
                    });
                } else {
                    self.entries.push(TimelineEntry::Notice {
                        id: format!("notice-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        level: TimelineNoticeLevel::Warning,
                        message: message.clone(),
                        exit: None,
                    });
                }
            }
            EventKind::AgentCompacted { .. } => {
                self.entries.push(TimelineEntry::Notice {
                    id: format!("notice-{}", event.seq),
                    seq: event.seq,
                    at: event.ts,
                    level: TimelineNoticeLevel::Info,
                    message: "上下文已压缩".into(),
                    exit: None,
                });
            }
            EventKind::AgentAdopted { message_id, .. } => {
                if message_id.is_some()
                    && let Some(turn) = self.running_turn_mut()
                {
                    turn.items.push(TranscriptItem::Warning {
                        message: "hub 已重启，这一轮由新的 hub 接管，继续运行".into(),
                    });
                } else {
                    let message = if message_id.is_some() {
                        "hub 已重启，这一轮由新的 hub 接管，继续运行"
                    } else {
                        "hub 已重启，会话已由新的 hub 接管"
                    };
                    self.entries.push(TimelineEntry::Notice {
                        id: format!("notice-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        level: TimelineNoticeLevel::Info,
                        message: message.into(),
                        exit: None,
                    });
                }
            }
            EventKind::AgentToolCallUpdated {
                tool_call_id,
                title: new_title,
                status: new_status,
                ..
            } => {
                self.update_call(tool_call_id, event.ts, |item| {
                    if let TranscriptItem::ToolCall { title, status, .. } = item {
                        if let Some(new_title) = new_title {
                            title.clone_from(new_title);
                        }
                        if let Some(new_status) = new_status {
                            *status = *new_status;
                        }
                    }
                });
            }
            EventKind::AgentSteered {
                message_id,
                text,
                attachments,
                ..
            } => {
                let read = self.read_early.remove(message_id);
                if let Some(turn) = self.active_turn_mut() {
                    turn.items.push(TranscriptItem::Steer {
                        message_id: *message_id,
                        text: text.clone(),
                        attachments: attachments.clone(),
                        read,
                    });
                }
            }
            EventKind::AgentSteerRead { message_id, .. } => {
                let found = self
                    .entries
                    .iter_mut()
                    .rev()
                    .filter_map(TimelineEntry::as_turn_mut)
                    .flat_map(|turn| turn.items.iter_mut())
                    .find(|item| {
                        matches!(item, TranscriptItem::Steer { message_id: id, .. } if id == message_id)
                    });
                match found {
                    Some(TranscriptItem::Steer { read, .. }) => *read = true,
                    _ => {
                        self.read_early.insert(*message_id);
                    }
                }
            }
            EventKind::AgentExited {
                cause,
                code,
                message,
                ..
            } => {
                self.pending_exit = Some((
                    AgentExit {
                        cause: *cause,
                        code: *code,
                    },
                    message.clone(),
                ));
            }
            EventKind::AgentError { message, .. } => {
                let exit = self
                    .pending_exit
                    .take()
                    .and_then(|(exit, exit_msg)| (exit_msg == *message).then_some(exit));
                if exit.is_none()
                    && let Some(turn) = self.running_turn_mut()
                {
                    turn.items.push(TranscriptItem::Error {
                        message: message.clone(),
                    });
                } else {
                    self.entries.push(TimelineEntry::Notice {
                        id: format!("notice-{}", event.seq),
                        seq: event.seq,
                        at: event.ts,
                        level: TimelineNoticeLevel::Error,
                        message: message.clone(),
                        exit,
                    });
                }
            }
            EventKind::AgentUsage {
                used,
                size,
                cost_usd,
                tokens,
                ..
            } => {
                self.usage = Some(merge_usage(
                    self.usage.take(),
                    *used,
                    *size,
                    *cost_usd,
                    tokens.clone(),
                ));
            }
            EventKind::AgentContext { parts, .. } => {
                if let Some(usage) = self.usage.as_mut() {
                    usage.parts = Some(parts.clone());
                }
            }
            _ => {}
        }
    }

    /// Updates a tool call by id and advances its turn's `last_output_at`. Updates usually
    /// land in the current turn, so search back from the newest.
    fn update_call(
        &mut self,
        tool_call_id: &str,
        at: DateTime<Utc>,
        apply: impl FnOnce(&mut TranscriptItem),
    ) {
        for turn in self.entries.iter_mut().rev().filter_map(TimelineEntry::as_turn_mut) {
            if let Some(item) = turn.items.iter_mut().find(|item| {
                matches!(item, TranscriptItem::ToolCall { tool_call_id: id, .. } if id == tool_call_id)
            }) {
                apply(item);
                advance_output_at(turn, at);
                return;
            }
        }
    }

    fn turn_mut(&mut self, id: MessageId) -> Option<&mut TranscriptTurn> {
        self.entries
            .iter_mut()
            .rev()
            .filter_map(TimelineEntry::as_turn_mut)
            .find(|t| t.message_id == id)
    }

    /// Strictly the currently running turn (`self.current`), never a previously completed turn.
    fn running_turn_mut(&mut self) -> Option<&mut TranscriptTurn> {
        let id = self.current?;
        self.turn_mut(id)
    }

    /// The running turn, else the last turn that started (only for late output/tool/steer events).
    fn active_turn_mut(&mut self) -> Option<&mut TranscriptTurn> {
        let id = match self.current {
            Some(id) => id,
            None => self
                .turns()
                .rev()
                .find(|t| t.started_at.is_some())?
                .message_id,
        };
        self.turn_mut(id)
    }
}

fn advance_output_at(turn: &mut TranscriptTurn, at: DateTime<Utc>) {
    turn.last_output_at = Some(match turn.last_output_at {
        Some(prev) if prev > at => prev,
        _ => at,
    });
}

/// Each agent's fold, kept between requests so a long conversation is not rebuilt from its
/// first event every time it is opened: a request folds only the events after `scanned`. The
/// event log only grows, so a fold plus the events after it is the same as folding them all.
/// Least recently used folds go once there are more than [`FoldCache::MAX_ENTRIES`] or they
/// hold more than [`FoldCache::MAX_BYTES`] between them.
#[derive(Default)]
pub(crate) struct FoldCache {
    inner: std::sync::Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    slots: HashMap<AgentId, CacheEntry>,
    tick: u64,
}

struct CacheEntry {
    slot: std::sync::Arc<tokio::sync::Mutex<FoldSlot>>,
    bytes: usize,
    used: u64,
}

/// One agent's fold and the event seq it has read up to (every event of the agent with a seq
/// up to `scanned` is in `fold`).
#[derive(Default)]
pub(crate) struct FoldSlot {
    pub fold: Fold,
    pub scanned: u64,
}

impl FoldCache {
    pub(crate) const MAX_ENTRIES: usize = 64;
    pub(crate) const MAX_BYTES: usize = 512 * 1024 * 1024;

    /// The agent's slot, locked: a second request for the same agent waits for the first and
    /// then reads the fold it left.
    pub(crate) async fn lock(&self, agent: AgentId) -> tokio::sync::OwnedMutexGuard<FoldSlot> {
        let slot = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.tick += 1;
            let tick = inner.tick;
            let entry = inner.slots.entry(agent).or_insert_with(|| CacheEntry {
                slot: Default::default(),
                bytes: 0,
                used: tick,
            });
            entry.used = tick;
            entry.slot.clone()
        };
        slot.lock_owned().await
    }

    /// Records how big the agent's fold is now and lets the oldest folds go if over budget.
    pub(crate) fn sized(&self, agent: AgentId, bytes: usize) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = inner.slots.get_mut(&agent) {
            entry.bytes = bytes;
        }
        loop {
            let total: usize = inner.slots.values().map(|e| e.bytes).sum();
            if inner.slots.len() <= Self::MAX_ENTRIES && total <= Self::MAX_BYTES {
                break;
            }
            let oldest = inner
                .slots
                .iter()
                .filter(|(id, _)| **id != agent)
                .min_by_key(|(_, e)| e.used)
                .map(|(id, _)| *id);
            match oldest {
                Some(id) => {
                    inner.slots.remove(&id);
                }
                None => break,
            }
        }
    }

    /// Forgets the agent's fold (its events are no longer what the fold was built from).
    pub(crate) fn forget(&self, agent: AgentId) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.slots.remove(&agent);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().unwrap().slots.len()
    }
}

/// A usage report folded into the last one. A driver that does not
/// know the context window yet says `size` 0 (Claude learns it only from the turn's result):
/// that keeps the window already known instead of emptying the ring until the turn ends. A
/// report with neither figure only carries tokens and cost. The breakdown (`parts`) arrives
/// after the turn; the last one is kept until then.
fn merge_usage(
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
mod tests {
    use chrono::Utc;
    use crossagents_core::{
        AgentId, EVENT_SCHEMA_VERSION, MessageSource, OutputStream, QueuedReason, StopReason,
        ToolDetail, ToolStatus,
    };
    use uuid::Uuid;

    use super::*;

    fn ev(seq: u64, kind: EventKind) -> Event {
        Event {
            seq,
            id: Uuid::now_v7(),
            ts: Utc::now(),
            schema: EVENT_SCHEMA_VERSION,
            kind,
        }
    }

    #[test]
    fn groups_output_and_tools_by_turn() {
        let id = AgentId::new();
        let (m1, m2, m3) = (MessageId::new(), MessageId::new(), MessageId::new());
        let out = |text: &str, stream| EventKind::AgentOutput {
            id,
            stream,
            text: text.into(),
        };
        let kinds = vec![
            EventKind::AgentInput {
                id,
                message_id: m1,
                text: "hi".into(),
                queued: false,
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
            EventKind::AgentTurnStarted { id, message_id: m1 },
            out("thinking", OutputStream::Thought),
            out("hel", OutputStream::Text),
            out("lo", OutputStream::Text),
            EventKind::AgentToolCall {
                id,
                tool_call_id: "t1".into(),
                title: "Read".into(),
                kind: Some("read".into()),
                status: ToolStatus::InProgress,
            },
            // A message queued while the first turn runs.
            EventKind::AgentInput {
                id,
                message_id: m2,
                text: "next".into(),
                queued: true,
                from: None,
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
            // One taken back before it started.
            EventKind::AgentInput {
                id,
                message_id: m3,
                text: "never mind".into(),
                queued: true,
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
            EventKind::AgentInputWithdrawn { id, message_id: m3 },
            EventKind::AgentToolCallUpdated {
                id,
                tool_call_id: "t1".into(),
                title: Some("Read a.rs".into()),
                status: Some(ToolStatus::Completed),
            },
            EventKind::AgentToolOutput {
                id,
                tool_call_id: "t1".into(),
                text: "fn main".into(),
            },
            EventKind::AgentToolDetail {
                id,
                tool_call_id: "t1".into(),
                detail: ToolDetail {
                    exit_code: Some(0),
                    ..ToolDetail::default()
                },
            },
            EventKind::AgentWarning {
                id,
                message: "retrying".into(),
            },
            EventKind::AgentTurnDiff {
                id,
                diff: "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n"
                    .into(),
                message_id: None,
                source: None,
            },
            out("done", OutputStream::Text),
            EventKind::AgentUsage {
                id,
                used: 10,
                size: 100,
                cost_usd: None,
                tokens: None,
            },
            EventKind::AgentTurnCompleted {
                id,
                message_id: m1,
                stop_reason: StopReason::EndTurn,
            },
        ];
        let mut fold = Fold::default();
        for (i, kind) in kinds.into_iter().enumerate() {
            fold.push(&ev(i as u64 + 1, kind));
        }

        assert_eq!(fold.last_seq, 17);
        let turns: Vec<&TranscriptTurn> = fold.turns().collect();
        assert_eq!(turns.len(), 3);
        let first = turns[0];
        assert_eq!(first.stop_reason, Some(StopReason::EndTurn));
        assert_eq!(first.from, Some(MessageSource::Human));
        assert_eq!(
            first.items,
            vec![
                TranscriptItem::Output {
                    stream: OutputStream::Thought,
                    text: "thinking".into()
                },
                TranscriptItem::Output {
                    stream: OutputStream::Text,
                    text: "hello".into()
                },
                TranscriptItem::ToolCall {
                    tool_call_id: "t1".into(),
                    title: "Read a.rs".into(),
                    kind: Some("read".into()),
                    status: ToolStatus::Completed,
                    output: Some("fn main".into()),
                    detail: Some(Box::new(ToolDetail {
                        exit_code: Some(0),
                        ..ToolDetail::default()
                    })),
                    has_detail: None,
                },
                TranscriptItem::Warning {
                    message: "retrying".into()
                },
                TranscriptItem::Output {
                    stream: OutputStream::Text,
                    text: "done".into()
                },
            ]
        );
        let stat = first.diff.as_ref().expect("turn diff");
        assert_eq!(stat.files.len(), 1);
        assert_eq!(stat.files[0].path, "a.rs");
        assert_eq!((stat.added, stat.removed), (1, 1));
        assert_eq!(stat.source, crossagents_core::DiffSource::Driver);
        assert!(fold.diffs[&m1].contains("+y"));
        let second = turns[1];
        assert_eq!(second.input, "next");
        assert!(second.started_at.is_none() && second.items.is_empty());
        // Taken back before it started: the row stays, marked, as the live events show it.
        let third = turns[2];
        assert_eq!(third.input, "never mind");
        assert_eq!(third.withdrawn, Some(true));
        assert!(third.started_at.is_none());
        assert_eq!(fold.usage.as_ref().map(|u| u.used), Some(10));
    }

    /// The snapshot carries what the live events said: why a waiting message waits, and
    /// that one taken back stays as a marked row instead of vanishing on a reload
    #[test]
    fn a_reload_keeps_the_queued_reason_and_the_withdrawal() {
        let id = AgentId::new();
        let (m1, m2) = (MessageId::new(), MessageId::new());
        let input = |message_id: MessageId, text: &str, queued_reason: Option<QueuedReason>| {
            EventKind::AgentInput {
                id,
                message_id,
                text: text.into(),
                queued: queued_reason.is_some(),
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason,
            }
        };
        let mut fold = Fold::default();
        fold.push(&ev(1, input(m1, "first", None)));
        fold.push(&ev(2, EventKind::AgentTurnStarted { id, message_id: m1 }));
        fold.push(&ev(3, input(m2, "second", Some(QueuedReason::TurnRunning))));
        let turns: Vec<&TranscriptTurn> = fold.turns().collect();
        assert_eq!(
            turns[1].queued_reason,
            Some(QueuedReason::TurnRunning),
            "the reason the live event carried is missing from the snapshot"
        );

        fold.push(&ev(
            4,
            EventKind::AgentInputWithdrawn { id, message_id: m2 },
        ));
        let turns: Vec<&TranscriptTurn> = fold.turns().collect();
        assert_eq!(turns.len(), 2, "the withdrawn row must stay");
        assert_eq!(turns[1].withdrawn, Some(true));
        assert!(turns[1].started_at.is_none());

        // A turn that already started cannot be withdrawn; it stays a started turn.
        fold.push(&ev(
            5,
            EventKind::AgentInputWithdrawn { id, message_id: m1 },
        ));
        let turns: Vec<&TranscriptTurn> = fold.turns().collect();
        assert_eq!(turns[0].withdrawn, None);
        assert!(turns[0].started_at.is_some());
    }

    #[test]
    fn a_steered_message_is_read_in_the_turn_it_joined() {
        let id = AgentId::new();
        let (m1, s1, s2, s3) = (
            MessageId::new(),
            MessageId::new(),
            MessageId::new(),
            MessageId::new(),
        );
        let kinds = vec![
            EventKind::AgentInput {
                id,
                message_id: m1,
                text: "start".into(),
                queued: false,
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
            EventKind::AgentTurnStarted { id, message_id: m1 },
            EventKind::AgentSteered {
                id,
                message_id: s1,
                text: "read me".into(),
                from: None,
                attachments: Vec::new(),
            },
            EventKind::AgentSteered {
                id,
                message_id: s2,
                text: "still waiting".into(),
                from: None,
                attachments: Vec::new(),
            },
            EventKind::AgentOutput {
                id,
                stream: OutputStream::Text,
                text: "working".into(),
            },
            EventKind::AgentSteerRead { id, message_id: s1 },
            // The driver reports the read and the runtime publishes the steer: the read
            // can come first and must not leave a stale unread bubble.
            EventKind::AgentSteerRead { id, message_id: s3 },
            EventKind::AgentSteered {
                id,
                message_id: s3,
                text: "read before it landed".into(),
                from: None,
                attachments: Vec::new(),
            },
        ];
        let mut fold = Fold::default();
        for (i, kind) in kinds.into_iter().enumerate() {
            fold.push(&ev(i as u64 + 1, kind));
        }
        let turns: Vec<&TranscriptTurn> = fold.turns().collect();
        assert_eq!(turns.len(), 1);
        let items = &turns[0].items;
        assert_eq!(
            items.as_slice(),
            [
                TranscriptItem::Steer {
                    message_id: s1,
                    text: "read me".into(),
                    attachments: Vec::new(),
                    read: true,
                },
                TranscriptItem::Steer {
                    message_id: s2,
                    text: "still waiting".into(),
                    attachments: Vec::new(),
                    read: false,
                },
                TranscriptItem::Output {
                    stream: OutputStream::Text,
                    text: "working".into(),
                },
                TranscriptItem::Steer {
                    message_id: s3,
                    text: "read before it landed".into(),
                    attachments: Vec::new(),
                    read: true,
                },
            ]
        );
    }

    #[test]
    fn keeps_how_the_process_ended_on_the_matching_error_notice() {
        let id = AgentId::new();
        let error = |message: &str| EventKind::AgentError {
            id,
            message: message.into(),
        };
        let mut fold = Fold::default();
        fold.push(&ev(
            1,
            EventKind::AgentExited {
                id,
                cause: Some(crossagents_core::ExitCause::Crashed),
                code: Some(3),
                message: "claude crashed (exit code 3)".into(),
            },
        ));
        fold.push(&ev(2, error("claude crashed (exit code 3)")));
        fold.push(&ev(3, error("not logged in")));

        assert_eq!(fold.entries.len(), 2);
        match &fold.entries[0] {
            TimelineEntry::Notice {
                level,
                message,
                exit,
                ..
            } => {
                assert_eq!(*level, TimelineNoticeLevel::Error);
                assert_eq!(message, "claude crashed (exit code 3)");
                let exit = exit.as_ref().expect("exit attached");
                assert_eq!(exit.cause, Some(crossagents_core::ExitCause::Crashed));
                assert_eq!(exit.code, Some(3));
            }
            other => panic!("expected error notice, got {other:?}"),
        }
        match &fold.entries[1] {
            TimelineEntry::Notice {
                level,
                message,
                exit,
                ..
            } => {
                assert_eq!(*level, TimelineNoticeLevel::Error);
                assert_eq!(message, "not logged in");
                assert!(exit.is_none());
            }
            other => panic!("expected second error notice, got {other:?}"),
        }
    }

    #[test]
    fn slices_timeline_entries_and_slims_tool_details() {
        let id = AgentId::new();
        let msgs: Vec<MessageId> = (0..5).map(|_| MessageId::new()).collect();
        let build_fold = || {
            let mut fold = Fold::default();
            let mut seq = 1;
            for (i, &m) in msgs.iter().enumerate() {
                fold.push(&ev(
                    seq,
                    EventKind::AgentInput {
                        id,
                        message_id: m,
                        text: format!("turn {i}"),
                        from: None,
                        reply_to: None,
                        thread: None,
                        reply_excerpt: None,
                        attachments: Vec::new(),
                        notices: Vec::new(),
                        queued: false,
                        queued_reason: None,
                    },
                ));
                seq += 1;
                fold.push(&ev(
                    seq,
                    EventKind::AgentTurnStarted { id, message_id: m },
                ));
                seq += 1;
                fold.push(&ev(
                    seq,
                    EventKind::AgentToolCall {
                        id,
                        tool_call_id: format!("tc-{i}"),
                        title: format!("run step {i}"),
                        kind: Some("bash".into()),
                        status: ToolStatus::Completed,
                    },
                ));
                seq += 1;
                fold.push(&ev(
                    seq,
                    EventKind::AgentToolOutput {
                        id,
                        tool_call_id: format!("tc-{i}"),
                        text: format!("huge output {i}"),
                    },
                ));
                seq += 1;
                fold.push(&ev(
                    seq,
                    EventKind::AgentTurnCompleted {
                        id,
                        message_id: m,
                        stop_reason: StopReason::EndTurn,
                    },
                ));
                seq += 1;
            }
            fold
        };

        let fold = build_fold();
        let (latest, total, has_more) = fold.page(Some(2), None, true);
        assert_eq!(total, 5);
        assert!(has_more);
        assert_eq!(latest.len(), 2);
        let latest_0 = latest[0].as_turn().expect("turn 3");
        let latest_1 = latest[1].as_turn().expect("turn 4");
        assert_eq!(latest_0.message_id, msgs[3]);
        assert_eq!(latest_1.message_id, msgs[4]);
        match &latest_0.items[0] {
            TranscriptItem::ToolCall {
                output,
                detail,
                has_detail,
                ..
            } => {
                assert!(output.is_none());
                assert!(detail.is_none());
                assert_eq!(*has_detail, Some(true));
            }
            other => panic!("expected ToolCall, got {other:?}"),
        }
        // The fold itself is untouched: a cached fold serves every page.
        assert_eq!(fold.entries.len(), 5);
        assert!(matches!(
            &fold.entries[3].as_turn().unwrap().items[0],
            TranscriptItem::ToolCall {
                output: Some(_),
                ..
            }
        ));

        let (older, total2, has_more2) = fold.page(Some(2), Some(latest_0.seq), true);
        assert_eq!(total2, 5);
        assert!(has_more2);
        assert_eq!(older[0].as_turn().unwrap().message_id, msgs[1]);
        assert_eq!(older[1].as_turn().unwrap().message_id, msgs[2]);

        let (oldest, _, has_more3) = fold.page(Some(5), Some(older[0].seq()), false);
        assert!(!has_more3);
        assert_eq!(oldest.len(), 1);
        assert_eq!(oldest[0].as_turn().unwrap().message_id, msgs[0]);

        // Everything before a cursor (no limit), and a cursor at seq 0 is an empty page.
        let (before, _, more) = fold.page(None, Some(latest_0.seq), false);
        assert_eq!(before.len(), 3);
        assert!(!more);
        let (none, _, _) = fold.page(Some(2), Some(0), false);
        assert!(none.is_empty());

        let (out, det) = fold.tool_call("tc-3").expect("tool call found");
        assert_eq!(out.as_deref(), Some("huge output 3"));
        assert!(det.is_none());
        assert!(
            fold.tool_call("tc-3").is_some(),
            "reading a call leaves it in the fold"
        );
        assert!(fold.approx_bytes() > 0);
    }

    #[tokio::test]
    async fn the_fold_cache_keeps_a_slot_per_agent_and_lets_the_oldest_go() {
        let cache = FoldCache::default();
        let a = AgentId::new();
        {
            let mut slot = cache.lock(a).await;
            slot.scanned = 7;
        }
        assert_eq!(
            cache.lock(a).await.scanned,
            7,
            "the slot is kept between requests"
        );
        for _ in 0..FoldCache::MAX_ENTRIES + 3 {
            let id = AgentId::new();
            drop(cache.lock(id).await);
            cache.sized(id, 1);
        }
        assert_eq!(cache.len(), FoldCache::MAX_ENTRIES);
        assert_eq!(
            cache.lock(a).await.scanned,
            0,
            "the least recently used went first"
        );
        // Over the byte budget: everything but the one just sized goes.
        let big = AgentId::new();
        drop(cache.lock(big).await);
        cache.sized(big, FoldCache::MAX_BYTES + 1);
        assert_eq!(cache.len(), 1);
        cache.forget(big);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn a_report_without_the_window_keeps_the_one_known() {
        let usage = |used, size| TranscriptUsage {
            used,
            size,
            cost_usd: None,
            tokens: None,
            parts: None,
        };
        let merged = merge_usage(Some(usage(10_000, 200_000)), 50_000, 0, Some(0.5), None);
        assert_eq!((merged.used, merged.size), (50_000, 200_000));
        assert_eq!(merged.cost_usd, Some(0.5));
        // Neither figure: only tokens and cost move.
        let merged = merge_usage(Some(merged), 0, 0, Some(0.7), None);
        assert_eq!(
            (merged.used, merged.size, merged.cost_usd),
            (50_000, 200_000, Some(0.7))
        );
        // A window that is said wins, and nothing known before is fine.
        let merged = merge_usage(Some(merged), 60_000, 1_000_000, None, None);
        assert_eq!((merged.used, merged.size), (60_000, 1_000_000));
        let first = merge_usage(None, 5_000, 0, None, None);
        assert_eq!((first.used, first.size), (5_000, 0));
    }

    #[test]
    fn last_output_at_advances_across_output_and_tools_and_survives_refold() {
        use chrono::TimeZone;

        let id = AgentId::new();
        let m1 = MessageId::new();
        let t = |sec: u32| Utc.with_ymd_and_hms(2026, 12, 1, 8, 0, sec).unwrap();
        let ev_at = |seq: u64, sec: u32, kind: EventKind| Event {
            seq,
            id: Uuid::now_v7(),
            ts: t(sec),
            schema: EVENT_SCHEMA_VERSION,
            kind,
        };

        let events = vec![
            ev_at(
                1,
                0,
                EventKind::AgentInput {
                    id,
                    message_id: m1,
                    text: "run".into(),
                    queued: false,
                    from: Some(MessageSource::Human),
                    reply_to: None,
                    thread: None,
                    reply_excerpt: None,
                    attachments: Vec::new(),
                    notices: Vec::new(),
                    queued_reason: None,
                },
            ),
            ev_at(2, 1, EventKind::AgentTurnStarted { id, message_id: m1 }),
            ev_at(
                3,
                5,
                EventKind::AgentOutput {
                    id,
                    stream: OutputStream::Text,
                    text: "working".into(),
                },
            ),
            ev_at(
                4,
                10,
                EventKind::AgentToolCall {
                    id,
                    tool_call_id: "tc1".into(),
                    title: "Bash".into(),
                    kind: Some("bash".into()),
                    status: ToolStatus::InProgress,
                },
            ),
            ev_at(
                5,
                15,
                EventKind::AgentToolOutput {
                    id,
                    tool_call_id: "tc1".into(),
                    text: "ok\n".into(),
                },
            ),
            ev_at(
                6,
                20,
                EventKind::AgentToolCallUpdated {
                    id,
                    tool_call_id: "tc1".into(),
                    title: None,
                    status: Some(ToolStatus::Completed),
                },
            ),
            ev_at(
                7,
                25,
                EventKind::AgentToolDetail {
                    id,
                    tool_call_id: "tc1".into(),
                    detail: ToolDetail {
                        exit_code: Some(0),
                        ..ToolDetail::default()
                    },
                },
            ),
            ev_at(
                8,
                30,
                EventKind::AgentTurnCompleted {
                    id,
                    message_id: m1,
                    stop_reason: StopReason::EndTurn,
                },
            ),
        ];

        // Incremental fold step-by-step
        let mut inc = Fold::default();
        inc.push(&events[0]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, None);
        inc.push(&events[1]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(1)));
        inc.push(&events[2]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(5)));
        inc.push(&events[3]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(10)));
        inc.push(&events[4]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(15)));
        inc.push(&events[5]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(20)));
        inc.push(&events[6]);
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(25)));
        inc.push(&events[7]);
        // Turn completion should not overwrite the last output timestamp.
        assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(25)));

        // Full refold from scratch produces the exact same result.
        let mut refold = Fold::default();
        for event in &events {
            refold.push(event);
        }
        assert_eq!(refold.entries, inc.entries);
        assert_eq!(refold.turns().next().unwrap().last_output_at, Some(t(25)));
    }

    #[test]
    fn duplicate_agent_input_is_deduplicated_by_message_id() {
        let id = AgentId::new();
        let m1 = MessageId::new();
        let input_ev = |seq: u64| Event {
            seq,
            id: Uuid::now_v7(),
            ts: Utc::now(),
            schema: EVENT_SCHEMA_VERSION,
            kind: EventKind::AgentInput {
                id,
                message_id: m1,
                text: "hello".into(),
                from: None,
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued: false,
                queued_reason: None,
            },
        };
        let mut fold = Fold::default();
        fold.push(&input_ev(1));
        fold.push(&input_ev(2));
        assert_eq!(
            fold.turns().count(),
            1,
            "duplicate AgentInput with identical message_id must not create two turns"
        );
    }

    #[test]
    fn pre_turn_and_idle_warnings_become_first_class_timeline_notices() {
        let id = AgentId::new();
        let m1 = MessageId::new();
        let mut fold = Fold::default();
        // Startup warnings emitted by antigravity-native / cursor-native BEFORE Turn 1.
        fold.push(&ev(
            1,
            EventKind::AgentWarning {
                id,
                message: "Antigravity CLI（agy）不支持按单次会话临时挂载 MCP".into(),
            },
        ));
        fold.push(&ev(
            2,
            EventKind::AgentWarning {
                id,
                message: "headless permissions notice".into(),
            },
        ));
        fold.push(&ev(
            3,
            EventKind::AgentInput {
                id,
                message_id: m1,
                text: "hello".into(),
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued: false,
                queued_reason: None,
            },
        ));
        fold.push(&ev(4, EventKind::AgentTurnStarted { id, message_id: m1 }));
        fold.push(&ev(
            5,
            EventKind::AgentWarning {
                id,
                message: "in-turn retry".into(),
            },
        ));
        fold.push(&ev(
            6,
            EventKind::AgentTurnCompleted {
                id,
                message_id: m1,
                stop_reason: StopReason::EndTurn,
            },
        ));
        // Idle warning after Turn 1 completes must NOT be stuffed into Turn 1.
        fold.push(&ev(
            7,
            EventKind::AgentWarning {
                id,
                message: "cannot resume previous session; started a new one".into(),
            },
        ));
        fold.push(&ev(8, EventKind::AgentCompacted { id }));
        fold.push(&ev(
            9,
            EventKind::AgentAdopted {
                id,
                message_id: None,
            },
        ));

        assert_eq!(fold.entries.len(), 6);
        assert!(matches!(
            &fold.entries[0],
            TimelineEntry::Notice {
                seq: 1,
                level: TimelineNoticeLevel::Warning,
                message,
                ..
            } if message.contains("Antigravity CLI")
        ));
        assert!(matches!(
            &fold.entries[1],
            TimelineEntry::Notice {
                seq: 2,
                level: TimelineNoticeLevel::Warning,
                ..
            }
        ));
        let turn = fold.entries[2].as_turn().expect("Turn 1 at index 2");
        assert_eq!(turn.items.len(), 1);
        assert!(matches!(
            &turn.items[0],
            TranscriptItem::Warning { message } if message == "in-turn retry"
        ));
        assert!(matches!(
            &fold.entries[3],
            TimelineEntry::Notice {
                seq: 7,
                level: TimelineNoticeLevel::Warning,
                message,
                ..
            } if message.contains("cannot resume")
        ));
        assert!(matches!(
            &fold.entries[4],
            TimelineEntry::Notice {
                seq: 8,
                level: TimelineNoticeLevel::Info,
                ..
            }
        ));
        assert!(matches!(
            &fold.entries[5],
            TimelineEntry::Notice {
                seq: 9,
                level: TimelineNoticeLevel::Info,
                ..
            }
        ));
    }
}
