//! A session's conversation, rebuilt from its events (`GET /v1/agents/{key}/transcript`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use crossagents_api_types::{
    AgentExit, TimelineEntry, TimelineNoticeLevel, TranscriptItem, TranscriptTurn, TranscriptUsage,
    TurnDiffStat,
};
use crossagents_core::{AgentId, Event, EventKind, MessageId, ToolDetail};

mod cache;
mod timeline;

pub(crate) use cache::{FoldCache, FoldSlot};
pub(crate) use timeline::apply_round_places;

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
                other => timeline::non_turn_approx_bytes(other),
            })
            .sum::<usize>()
            + self.diffs.values().map(String::len).sum::<usize>()
    }

    pub(crate) fn push(&mut self, event: &Event) {
        self.last_seq = self.last_seq.max(event.seq);
        if self.lifecycle.push(event, &mut self.entries) {
            return;
        }
        if let Some(id) = event.kind.agent_id()
            && !self.lifecycle.matches_agent(id)
        {
            return;
        }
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
                    if let TranscriptItem::ToolCall { title, detail, .. } = item {
                        if let Some(command) = &new.command {
                            title.clone_from(command);
                        }
                        merge_tool_detail(detail.get_or_insert_with(Default::default), new);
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
                    if let TranscriptItem::ToolCall { title, status, detail, .. } = item {
                        if let Some(new_title) = new_title
                            && detail.as_ref().is_none_or(|d| d.command.is_none())
                        {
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

/// Detail events can carry different fields at different stages of a tool call.
fn merge_tool_detail(detail: &mut ToolDetail, update: &ToolDetail) {
    macro_rules! update_field {
        ($($field:ident),+ $(,)?) => {$(
            if let Some(value) = &update.$field {
                detail.$field = Some(value.clone());
            }
        )+};
    }
    update_field!(command, cwd, output, arguments, result, error);
    detail.exit_code = update.exit_code.or(detail.exit_code);
    detail.duration_ms = update.duration_ms.or(detail.duration_ms);
    if !update.changes.is_empty() {
        detail.changes.clone_from(&update.changes);
    }
}

fn advance_output_at(turn: &mut TranscriptTurn, at: DateTime<Utc>) {
    turn.last_output_at = Some(match turn.last_output_at {
        Some(prev) if prev > at => prev,
        _ => at,
    });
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
