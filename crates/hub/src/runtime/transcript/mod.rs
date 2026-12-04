//! A session's conversation, rebuilt from its events (`GET /v1/agents/{key}/transcript`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use crossagents_api_types::{
    AgentExit, MessageReceipt, TimelineEntry, TimelineNoticeLevel, ToolCallDetailResponse,
    ToolDetailTarget, TranscriptItem, TranscriptTurn, TranscriptUsage, TurnDiffStat,
};
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalKey, ApprovalReceipt, ApprovalResolution, ApprovalUnknownReason,
    ProtocolToolCallLink, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{AgentId, Event, EventKind, MessageId};

mod cache;
mod page;
mod timeline;
mod tool_calls;

pub(crate) use cache::{FoldCache, FoldSlot};
pub(crate) use timeline::apply_round_places;
use tool_calls::{append_tool_output, merge_tool_call, merge_tool_detail, tool_call_index};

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

    fn fold_approval(
        &mut self,
        event: &Event,
        key: &ApprovalKey,
        resolved: Option<(&String, &String, ApprovalResolution)>,
        delivered: Option<ApprovalDelivery>,
        link: Option<&ProtocolToolCallLink>,
    ) {
        let index = *self.approval_indices.entry(key.clone()).or_insert_with(|| {
            let index = self.entries.len();
            self.entries.push(TimelineEntry::Approval {
                seq: event.seq,
                at: event.ts,
                receipt: ApprovalReceipt::new(key.clone()),
                request_kind: String::new(),
                title: String::new(),
                link: None,
            });
            index
        });
        let Some(TimelineEntry::Approval {
            receipt,
            request_kind,
            title,
            link: saved_link,
            ..
        }) = self.entries.get_mut(index)
        else {
            return;
        };
        if let Some((kind, display, resolution)) = resolved {
            if request_kind.is_empty() {
                *request_kind = kind.clone();
                *title = display.clone();
            }
            receipt.record_resolution(key, resolution);
        }
        if let Some(delivery) = delivered {
            if receipt.resolution().is_none() {
                receipt.record_resolution(
                    key,
                    ApprovalResolution::Unknown {
                        reason: ApprovalUnknownReason::ResolutionLost,
                    },
                );
            }
            receipt.record_delivery(key, delivery);
        }
        if saved_link.is_none() {
            *saved_link = link.cloned();
        }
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

    pub(crate) fn push(&mut self, event: &Event) {
        if event.seq <= self.last_seq {
            return;
        }
        self.last_seq = event.seq;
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
                if self.messages.contains_key(message_id) {
                    return;
                }
                self.messages.insert(*message_id, MessageReceipt {
                    accepted_seq: event.seq,
                    accepted_at: event.ts,
                    execution_seq: None,
                    message_id: *message_id,
                    input: text.clone(),
                    from: from.clone(),
                    reply_to: *reply_to,
                    thread: *thread,
                    reply_excerpt: reply_excerpt.clone(),
                    attachments: attachments.clone(),
                    notices: notices.clone(),
                    queued_reason: *queued_reason,
                    withdrawn: None,
                });
                self.entries.push(TimelineEntry::Receipt {
                    seq: event.seq,
                    at: event.ts,
                    message_id: *message_id,
                });
            }
            EventKind::AgentInputRefused { message_id, text, from, reason, .. } => {
                self.entries.push(TimelineEntry::InputRefused {
                    seq: event.seq,
                    at: event.ts,
                    message_id: *message_id,
                    text: text.clone(),
                    from: from.clone(),
                    reason: *reason,
                });
            }
            EventKind::AgentInputUpdated { message_id, text, .. } => {
                if self.turn_mut(*message_id).is_none()
                    && let Some(receipt) = self.messages.get_mut(message_id)
                {
                    receipt.input.clone_from(text);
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
                if self.turn_mut(*message_id).is_none()
                    && let Some(receipt) = self.messages.get_mut(message_id)
                {
                    receipt.withdrawn = Some(true);
                }
            }
            EventKind::AgentTurnStarted { message_id, .. } => {
                if self.turn_mut(*message_id).is_some() {
                    return;
                }
                self.current = Some(*message_id);
                if let Some(receipt) = self.messages.get_mut(message_id) {
                    receipt.execution_seq = Some(event.seq);
                }
                self.execution_indices.insert(*message_id, self.entries.len());
                self.entries.push(TimelineEntry::Turn(Box::new(TranscriptTurn {
                    seq: event.seq,
                    message_id: *message_id,
                    started_at: event.ts,
                    completed_at: None,
                    last_output_at: Some(event.ts),
                    stop_reason: None,
                    items: Vec::new(),
                    diff: None,
                })));
            }
            EventKind::AgentTurnCompleted {
                message_id,
                stop_reason,
                ..
            } => {
                if self.current == Some(*message_id) {
                    self.current = None;
                }
                if let Some(turn) = self.turn_mut(*message_id)
                    && turn.completed_at.is_none()
                {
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
            EventKind::AgentToolObserved {
                key,
                started,
                title,
                kind,
                lifecycle,
                output_delta,
                detail_snapshot,
                ..
            } => {
                if !self.lifecycle.matches_agent(key.agent_id) {
                    return;
                }
                let Some(turn) = self.turn_mut(key.message_id) else {
                    return;
                };
                let index = if let Some(index) = tool_call_index(turn, key) {
                    merge_tool_call(
                        &mut turn.items[index],
                        key,
                        title.as_deref(),
                        kind.as_deref(),
                        *lifecycle,
                    );
                    index
                } else if *started && let Some(lifecycle) = lifecycle {
                    let index = turn.items.len();
                    turn.items.push(TranscriptItem::ToolCall {
                        key: Some(key.clone()),
                        tool_call_id: key.vendor_call_id.clone(),
                        title: title.clone().unwrap_or_default(),
                        kind: kind.clone(),
                        lifecycle: *lifecycle,
                        output: None,
                        detail: None,
                        has_detail: None,
                    });
                    index
                } else {
                    return;
                };
                let item = &mut turn.items[index];
                if let Some(text) = output_delta {
                    append_tool_output(item, text);
                }
                if let Some(detail) = detail_snapshot {
                    merge_tool_detail(item, detail);
                }
                advance_output_at(turn, event.ts);
            }
            // Historical events lack a session/turn key and structured outcome. Keep the
            // original card at its recorded turn, with an explicitly unknown result.
            EventKind::AgentToolCall {
                tool_call_id,
                title,
                kind,
                ..
            } => {
                let Some(message_id) = self.current else {
                    return;
                };
                self.legacy_call_turn
                    .entry(tool_call_id.clone())
                    .or_insert(message_id);
                let Some(turn) = self.turn_mut(message_id) else {
                    return;
                };
                // A second historical start is another durable record. Without a key
                // we cannot establish whether it is a replay or a distinct call.
                turn.items.push(TranscriptItem::ToolCall {
                    key: None,
                    tool_call_id: tool_call_id.clone(),
                    title: title.clone(),
                    kind: kind.clone(),
                    lifecycle: ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown {
                            evidence: UnknownEvidence::LegacyMissingEvidence,
                        },
                    },
                    output: None,
                    detail: None,
                    has_detail: None,
                });
                advance_output_at(turn, event.ts);
            }
            EventKind::AgentToolOutput {
                tool_call_id, text, ..
            } => {
                self.update_legacy_call(tool_call_id, event.ts, |item| {
                    append_tool_output(item, text)
                });
            }
            EventKind::AgentToolDetail {
                tool_call_id,
                detail,
                ..
            } => {
                self.update_legacy_call(tool_call_id, event.ts, |item| {
                    merge_tool_detail(item, detail)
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
                        .next_back()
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
            EventKind::AgentApprovalResolved {
                key,
                kind,
                title,
                resolution,
                link,
                ..
            } => {
                self.fold_approval(
                    event,
                    key,
                    Some((kind, title, *resolution)),
                    None,
                    link.as_ref(),
                );
            }
            EventKind::AgentApprovalDelivered {
                key,
                delivery,
                link,
                ..
            } => {
                self.fold_approval(event, key, None, Some(*delivery), link.as_ref());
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
                        message: format!("{title} · 审批结果未知（历史记录）"),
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
            // Missing lifecycle evidence cannot settle a historical call. Only its display
            // title may be updated within its original, unambiguous active turn.
            EventKind::AgentToolCallUpdated {
                tool_call_id,
                title: Some(new_title),
                ..
            } => {
                self.update_legacy_call(tool_call_id, event.ts, |item| {
                    if let TranscriptItem::ToolCall { title, detail, .. } = item
                        && detail
                            .as_ref()
                            .is_none_or(|detail| detail.command.is_none())
                    {
                        title.clone_from(new_title);
                    }
                });
            }
            EventKind::AgentSteered {
                message_id,
                parent_message_id,
                from,
                text,
                attachments,
                ..
            } => {
                if !self.steered.insert(*message_id) {
                    return;
                }
                // Old events lack the parent. Only use execution order known at this event.
                let parent = parent_message_id
                    .or(self.current)
                    .or_else(|| self.turns().next_back().map(|turn| turn.message_id));
                let read_at = self.read_early.remove(message_id);
                if let Some(turn) = parent.and_then(|id| self.turn_mut(id)) {
                    turn.items.push(TranscriptItem::Steer {
                        message_id: *message_id,
                        parent_message_id: *parent_message_id,
                        text: text.clone(),
                        from: from.clone(),
                        attachments: attachments.clone(),
                        seq: event.seq,
                        accepted_at: event.ts,
                        read_at,
                    });
                } else {
                    self.entries.push(TimelineEntry::UnattachedSteer {
                        seq: event.seq,
                        at: event.ts,
                        message_id: *message_id,
                        parent_message_id: *parent_message_id,
                        from: from.clone(),
                        text: text.clone(),
                        attachments: attachments.clone(),
                        read_at,
                    });
                }
            }
            EventKind::AgentSteerRead { message_id, .. } => {
                let found = self.entries.iter_mut().rev().find_map(|entry| match entry {
                    TimelineEntry::Turn(turn) => {
                        turn.items.iter_mut().find_map(|item| match item {
                            TranscriptItem::Steer {
                                message_id: id,
                                read_at,
                                ..
                            } if id == message_id => Some(read_at),
                            _ => None,
                        })
                    }
                    TimelineEntry::UnattachedSteer {
                        message_id: id,
                        read_at,
                        ..
                    } if id == message_id => Some(read_at),
                    _ => None,
                });
                if let Some(read_at) = found {
                    read_at.get_or_insert(event.ts);
                } else {
                    self.read_early.entry(*message_id).or_insert(event.ts);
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

    fn update_legacy_call(
        &mut self,
        id: &str,
        at: DateTime<Utc>,
        apply: impl FnOnce(&mut TranscriptItem),
    ) {
        // Old events are display-only. Reused ids and observations after a turn ended
        // are ambiguous, so leave them in the durable log without assigning them.
        let Some(message_id) = self.current else {
            return;
        };
        if self.legacy_call_turn.get(id) != Some(&message_id) {
            return;
        }
        if let Some(turn) = self.turn_mut(message_id) {
            let mut matching = turn.items.iter_mut().filter(|item| {
                matches!(item,
                TranscriptItem::ToolCall { key: None, tool_call_id, .. } if tool_call_id == id)
            });
            if let Some(item) = matching.next()
                && matching.next().is_none()
            {
                apply(item);
                advance_output_at(turn, at);
            }
        }
    }

    fn turn_mut(&mut self, id: MessageId) -> Option<&mut TranscriptTurn> {
        let index = *self.execution_indices.get(&id)?;
        self.entries.get_mut(index)?.as_turn_mut()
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
                .next_back()?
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
