use crossagents_core::tool_lifecycle::{
    LifecycleRecord, MergeResult, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{AgentStatus, Event, EventKind};

use crate::{
    CommandTrace, CommandTraceEvidence, LaneMark, LaneMarkKind, McpExecutionTrace, McpRequestTrace,
    Spent, TurnTrace,
};

use super::Tracer;

/// A context below this many tokens is too small for a drop to mean a compaction.
const COMPACT_FROM: u64 = 20_000;

/// Characters of a failed command's output kept.
const TAIL: usize = 600;

impl Tracer {
    fn push_tool_observation(&mut self, event: &Event) {
        let EventKind::AgentToolObserved {
            id,
            key,
            started,
            title,
            kind,
            lifecycle,
            output_delta,
            detail_snapshot,
        } = &event.kind
        else {
            return;
        };
        if key.agent_id != *id {
            return;
        }
        if *started && kind.as_deref() == Some("execute") && !self.keyed_commands.contains_key(key)
        {
            let Some(&lane) = self.turn_lanes.get(&(key.agent_id, key.message_id)) else {
                return;
            };
            let Some(lifecycle) = lifecycle else {
                return;
            };
            let commands = &mut self.lane_mut(lane).commands;
            commands.push(CommandTrace {
                agent: *id,
                command: title.clone().unwrap_or_default(),
                evidence: CommandTraceEvidence::VendorTool {
                    key: key.clone(),
                    lifecycle: *lifecycle,
                },
                duration_ms: None,
                at: event.ts,
                output_tail: None,
            });
            let index = commands.len() - 1;
            self.keyed_commands.insert(key.clone(), (lane, index));
        }
        let Some(&(lane, index)) = self.keyed_commands.get(key) else {
            return;
        };
        let command = &mut self.lane_mut(lane).commands[index];
        let CommandTraceEvidence::VendorTool {
            key: previous_key,
            lifecycle: previous,
        } = &mut command.evidence
        else {
            return;
        };
        if let Some(lifecycle) = lifecycle {
            let mut record = LifecycleRecord::new(previous_key.clone(), *previous);
            if matches!(
                record.observe(key, *lifecycle),
                MergeResult::Stale | MergeResult::Conflict | MergeResult::IdentityMismatch
            ) {
                return;
            }
            *previous = *record.lifecycle();
        }
        if let Some(detail) = detail_snapshot {
            if let Some(text) = &detail.command {
                command.command.clone_from(text);
            }
            command.duration_ms = detail.duration_ms.or(command.duration_ms);
            if let Some(output) = &detail.output {
                command.output_tail = Some(tail(output));
            }
        }
        if let Some(delta) = output_delta {
            let mut output = command.output_tail.take().unwrap_or_default();
            output.push_str(delta);
            command.output_tail = Some(tail(&output));
        }
    }

    fn push_mcp(&mut self, event: &Event) {
        match &event.kind {
            EventKind::AgentMcpRequest {
                key,
                tool,
                lifecycle,
            } => {
                if *lifecycle == ToolLifecycle::Pending && !self.mcp_requests.contains_key(key) {
                    let Some(&lane) = self.lanes.get(&key.agent_id) else {
                        return;
                    };
                    let requests = &mut self.lane_mut(lane).mcp_requests;
                    requests.push(McpRequestTrace {
                        key: Some(key.clone()),
                        agent: key.agent_id,
                        tool: tool.clone(),
                        at: event.ts,
                        lifecycle: *lifecycle,
                        caller_disconnected: false,
                        execution: None,
                    });
                    let index = requests.len() - 1;
                    self.mcp_requests.insert(key.clone(), (lane, index));
                } else if let Some(&(lane, index)) = self.mcp_requests.get(key) {
                    let request = &mut self.lane_mut(lane).mcp_requests[index];
                    let mut record = LifecycleRecord::new(key.clone(), request.lifecycle);
                    if record.observe(key, *lifecycle) == MergeResult::Applied {
                        request.lifecycle = *record.lifecycle();
                    }
                }
            }
            EventKind::AgentMcpExecution {
                key,
                tool,
                lifecycle,
            } => {
                let Some(&(lane, index)) = self.mcp_requests.get(&key.request) else {
                    return;
                };
                let request = &mut self.lane_mut(lane).mcp_requests[index];
                if request.tool.as_ref() != Some(tool) {
                    return;
                }
                match &mut request.execution {
                    None if *lifecycle == ToolLifecycle::Running => {
                        request.execution = Some(McpExecutionTrace {
                            key: key.clone(),
                            started_at: event.ts,
                            completed_at: None,
                            lifecycle: *lifecycle,
                        });
                    }
                    Some(execution) => {
                        let mut record =
                            LifecycleRecord::new(execution.key.clone(), execution.lifecycle);
                        if record.observe(key, *lifecycle) == MergeResult::Applied {
                            execution.lifecycle = *record.lifecycle();
                            if matches!(execution.lifecycle, ToolLifecycle::Terminal { .. }) {
                                execution.completed_at = Some(event.ts);
                            }
                        }
                    }
                    _ => {}
                }
            }
            EventKind::AgentMcpCallerDisconnected { key } => {
                if let Some(&(lane, index)) = self.mcp_requests.get(key) {
                    self.lane_mut(lane).mcp_requests[index].caller_disconnected = true;
                }
            }
            _ => {}
        }
    }

    pub(super) fn push_agent(&mut self, event: &Event) {
        if matches!(
            event.kind,
            EventKind::AgentMcpRequest { .. }
                | EventKind::AgentMcpExecution { .. }
                | EventKind::AgentMcpCallerDisconnected { .. }
        ) {
            self.push_mcp(event);
            return;
        }
        let Some(agent) = event.kind.agent_id() else {
            return;
        };
        if matches!(event.kind, EventKind::AgentToolObserved { .. }) {
            self.push_tool_observation(event);
            return;
        }
        let Some(&lane) = self.lanes.get(&agent) else {
            return;
        };
        match &event.kind {
            EventKind::AgentToolUsed { tool, .. } => {
                self.lane_mut(lane).mcp_requests.push(McpRequestTrace {
                    key: None,
                    agent,
                    tool: Some(tool.clone()),
                    at: event.ts,
                    lifecycle: ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown {
                            evidence: UnknownEvidence::LegacyMissingEvidence,
                        },
                    },
                    caller_disconnected: false,
                    execution: None,
                });
            }
            EventKind::AgentTurnStarted { message_id, .. } => {
                self.commands.retain(|(owner, _), _| *owner != agent);
                self.turn_lanes.insert((agent, *message_id), lane);
                self.lane_mut(lane).turns.push(TurnTrace {
                    agent,
                    message_id: *message_id,
                    started_at: event.ts,
                    completed_at: None,
                    stop_reason: None,
                    error: None,
                });
            }
            EventKind::AgentTurnCompleted {
                message_id,
                stop_reason,
                ..
            } => {
                if let Some(turn) = self
                    .lane_mut(lane)
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|t| t.message_id == *message_id)
                {
                    turn.completed_at = Some(event.ts);
                    turn.stop_reason = Some(*stop_reason);
                }
            }
            EventKind::AgentError { message, .. } | EventKind::AgentExited { message, .. } => {
                if let Some(turn) = self
                    .lane_mut(lane)
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|t| t.agent == agent)
                {
                    turn.error.get_or_insert_with(|| message.clone());
                }
            }
            EventKind::AgentToolCall {
                tool_call_id,
                title,
                kind,
                ..
            } if kind.as_deref() == Some("execute") => {
                if self.commands.contains_key(&(agent, tool_call_id.clone())) {
                    return;
                }
                let commands = &mut self.lane_mut(lane).commands;
                commands.push(CommandTrace {
                    agent,
                    command: title.clone(),
                    evidence: CommandTraceEvidence::Unknown { checker: false },
                    duration_ms: None,
                    at: event.ts,
                    output_tail: None,
                });
                let index = commands.len() - 1;
                let identity = (agent, tool_call_id.clone());
                let address = self
                    .legacy_seen
                    .insert(identity.clone())
                    .then_some((lane, index));
                self.commands.insert(identity, address);
            }
            EventKind::AgentToolDetail {
                tool_call_id,
                detail,
                ..
            } => {
                let Some(&Some((lane, index))) = self.commands.get(&(agent, tool_call_id.clone()))
                else {
                    return;
                };
                let command = &mut self.lane_mut(lane).commands[index];
                if let Some(text) = &detail.command {
                    command.command = text.clone();
                }
                command.duration_ms = detail.duration_ms.or(command.duration_ms);
                if let Some(output) = &detail.output {
                    command.output_tail = Some(tail(output));
                }
            }
            EventKind::AgentStatusChanged {
                to: AgentStatus::Starting,
                ..
            } => {
                self.sessions.remove(&agent);
            }
            EventKind::AgentModelChanged {
                model,
                effort,
                from_model,
                from_effort,
                ..
            } => {
                let name = |m: &Option<String>, e: &Option<String>| {
                    let m = m.as_deref().unwrap_or("默认");
                    match e {
                        Some(e) => format!("{m} ({e})"),
                        None => m.to_owned(),
                    }
                };
                let text = format!(
                    "{} → {}",
                    name(from_model, from_effort),
                    name(model, effort)
                );
                self.lane_mut(lane).marks.push(LaneMark {
                    at: event.ts,
                    agent,
                    kind: LaneMarkKind::ModelChanged,
                    text: Some(text),
                });
            }
            EventKind::AgentUsage {
                used,
                cost_usd,
                tokens,
                ..
            } => {
                let session = self.sessions.entry(agent).or_default();
                // No event says a context was compacted: a sharp drop of what is in use within
                // one session is one.
                let before = session.used;
                session.used = *used;
                let compacted = before >= COMPACT_FROM && *used > 0 && *used * 10 <= before * 6;
                let now_tokens = tokens.as_ref().map_or(session.tokens, |t| t.total);
                let now_usd = cost_usd.unwrap_or(session.usd);
                let add = Spent {
                    tokens: now_tokens.saturating_sub(session.tokens),
                    cost_usd: (now_usd - session.usd).max(0.0),
                };
                session.tokens = now_tokens;
                session.usd = now_usd;
                let spent = &mut self.lane_mut(lane).spent;
                spent.tokens += add.tokens;
                spent.cost_usd += add.cost_usd;
                self.trace.spent.tokens += add.tokens;
                self.trace.spent.cost_usd += add.cost_usd;
                if compacted {
                    self.lane_mut(lane).marks.push(LaneMark {
                        at: event.ts,
                        agent,
                        kind: LaneMarkKind::Compacted,
                        text: Some(format!("{}k → {}k", before / 1000, used / 1000)),
                    });
                }
            }
            _ => {}
        }
    }
}

fn tail(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= TAIL {
        return text.to_owned();
    }
    format!(
        "…{}",
        chars[chars.len() - TAIL..].iter().collect::<String>()
    )
}
