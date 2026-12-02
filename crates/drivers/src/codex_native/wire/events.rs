use crossagents_core::{
    FileChange, OutputStream, SessionEventKind, StopReason, TokenUsage, ToolDetail, ToolStatus,
};
use serde_json::Value;

use super::limits::rate_limits;
use super::method;

/// The thread id in a start / resume / fork response.
pub(crate) fn thread_id_of(response: &Value) -> Option<&str> {
    response.pointer("/thread/id")?.as_str()
}

/// The thread a server message is about. Legacy approvals call it `conversationId`.
pub(crate) fn thread_of(params: &Value) -> Option<&str> {
    params
        .get("threadId")
        .or_else(|| params.get("conversationId"))
        .and_then(Value::as_str)
}

pub(crate) fn stop_reason(turn_status: &str) -> StopReason {
    match turn_status {
        "interrupted" => StopReason::Cancelled,
        "failed" => StopReason::Error,
        _ => StopReason::EndTurn,
    }
}

/// A finished turn, from `turn/completed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnEnd {
    pub turn_id: String,
    pub status: String,
}

pub(crate) fn turn_end(params: &Value) -> Option<TurnEnd> {
    let turn = params.get("turn")?;
    Some(TurnEnd {
        turn_id: turn.get("id")?.as_str()?.to_owned(),
        status: turn
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("completed")
            .to_owned(),
    })
}

pub(crate) fn turn_started_id(params: &Value) -> Option<&str> {
    params.pointer("/turn/id")?.as_str()
}

/// The counts of one `TokenUsage` object of `thread/tokenUsage/updated` (`total` or `last`).
/// `total` is the whole thread's history, not one session's: see `ThreadSink::emit`.
pub(crate) fn token_counts(usage: &Value) -> TokenUsage {
    let num = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    TokenUsage {
        input: num("inputTokens"),
        cached_input: num("cachedInputTokens"),
        cache_write_input: num("cacheWriteInputTokens"),
        output: num("outputTokens"),
        reasoning_output: num("reasoningOutputTokens"),
        total: num("totalTokens"),
        requests: None,
    }
}

/// Translates one notification into hub events (none for the ones the hub ignores).
pub(crate) fn translate(method: &str, params: &Value) -> Vec<SessionEventKind> {
    let str_at = |pointer: &str| params.pointer(pointer).and_then(Value::as_str);
    let turn_id = || str_at("/turnId").map(str::to_owned);
    let event = match method {
        method::AGENT_MESSAGE_DELTA => SessionEventKind::Output {
            stream: OutputStream::Text,
            text: str_at("/delta").unwrap_or_default().to_owned(),
        },
        method::REASONING_SUMMARY_DELTA | method::REASONING_TEXT_DELTA => {
            SessionEventKind::Output {
                stream: OutputStream::Thought,
                text: str_at("/delta").unwrap_or_default().to_owned(),
            }
        }
        method::TURN_STARTED => SessionEventKind::TurnStarted {
            turn_id: turn_started_id(params).map(str::to_owned),
        },
        method::TURN_COMPLETED => {
            let Some(end) = turn_end(params) else {
                return Vec::new();
            };
            SessionEventKind::TurnCompleted {
                stop_reason: stop_reason(&end.status),
                turn_id: Some(end.turn_id),
            }
        }
        method::TURN_DIFF => SessionEventKind::TurnDiff {
            turn_id: turn_id(),
            diff: str_at("/diff").unwrap_or_default().to_owned(),
        },
        // Codex compacted the history itself (its context filled up). The `contextCompaction`
        // item says the same thing; both are read, as one is being retired for the other.
        method::THREAD_COMPACTED => SessionEventKind::Compacted,
        method::COMMAND_OUTPUT_DELTA => {
            let (Some(id), Some(text)) = (str_at("/itemId"), str_at("/delta")) else {
                return Vec::new();
            };
            SessionEventKind::ToolOutput {
                tool_call_id: id.to_owned(),
                text: text.to_owned(),
            }
        }
        method::ITEM_STARTED => {
            let Some(item) = params.get("item") else {
                return Vec::new();
            };
            let Some((id, title, kind)) = tool_call(item) else {
                return Vec::new();
            };
            let mut events = vec![SessionEventKind::ToolCall {
                tool_call_id: id.clone(),
                title,
                kind: Some(kind.to_owned()),
                status: item_status(item).unwrap_or(ToolStatus::InProgress),
            }];
            // File changes carry their diffs before they are applied.
            if let Some(detail) = tool_detail(item).filter(|d| !d.changes.is_empty()) {
                events.push(SessionEventKind::ToolDetail {
                    tool_call_id: id,
                    detail,
                });
            }
            return events;
        }
        method::ITEM_COMPLETED => {
            let Some(item) = params.get("item") else {
                return Vec::new();
            };
            if item.get("type").and_then(Value::as_str) == Some("contextCompaction") {
                return vec![SessionEventKind::Compacted];
            }
            let Some((id, _, _)) = tool_call(item) else {
                return Vec::new();
            };
            let mut events = Vec::new();
            if let Some(detail) = tool_detail(item) {
                events.push(SessionEventKind::ToolDetail {
                    tool_call_id: id.clone(),
                    detail,
                });
            }
            events.push(SessionEventKind::ToolCallUpdated {
                tool_call_id: id,
                title: None,
                status: Some(item_status(item).unwrap_or(ToolStatus::Completed)),
            });
            return events;
        }
        method::TOKEN_USAGE => {
            let usage = params.get("tokenUsage").unwrap_or(&Value::Null);
            let num = |v: &Value, key: &str| v.get(key).and_then(Value::as_u64).unwrap_or(0);
            let last = usage.get("last").unwrap_or(&Value::Null);
            let total = usage.get("total").unwrap_or(&Value::Null);
            SessionEventKind::Usage {
                used: num(last, "totalTokens"),
                size: usage
                    .get("modelContextWindow")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                cost_usd: None,
                tokens: Some(token_counts(total)),
            }
        }
        method::RATE_LIMITS => SessionEventKind::RateLimits {
            limits: rate_limits(params.get("rateLimits").unwrap_or(&Value::Null)),
        },
        method::ERROR => {
            let message = error_message(params.get("error").unwrap_or(&Value::Null));
            if params.get("willRetry").and_then(Value::as_bool) == Some(true) {
                SessionEventKind::Warning {
                    message: format!("{message} (retrying)"),
                }
            } else {
                SessionEventKind::Error { message }
            }
        }
        method::WARNING => SessionEventKind::Warning {
            message: str_at("/message").unwrap_or_default().to_owned(),
        },
        _ => return Vec::new(),
    };
    vec![event]
}

/// `(id, title, kind)` for items that are tool calls.
fn tool_call(item: &Value) -> Option<(String, String, &'static str)> {
    let id = item.get("id")?.as_str()?.to_owned();
    let str_of = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
    let (title, kind) = match item.get("type")?.as_str()? {
        // `commandActions` holds what the model asked for, without the shell wrapper
        // (`powershell.exe -Command '...'`) that `command` carries.
        "commandExecution" => {
            let actions: Vec<&str> = item
                .get("commandActions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.get("command")?.as_str())
                .collect();
            let title = if actions.is_empty() {
                str_of("command").to_owned()
            } else {
                actions.join(" && ")
            };
            (title, "execute")
        }
        "fileChange" => {
            let paths: Vec<&str> = item
                .get("changes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| c.get("path")?.as_str())
                .collect();
            (format!("Edit {}", paths.join(", ")), "edit")
        }
        "mcpToolCall" => (format!("{}.{}", str_of("server"), str_of("tool")), "mcp"),
        "dynamicToolCall" => (str_of("tool").to_owned(), "tool"),
        "collabAgentToolCall" => (str_of("tool").to_owned(), "agent"),
        "webSearch" => (format!("Web search {}", str_of("query")), "search"),
        "imageView" => (format!("View {}", str_of("path")), "read"),
        "imageGeneration" => ("Generate image".to_owned(), "other"),
        _ => return None,
    };
    Some((id, title.trim().to_owned(), kind))
}

/// What an item did, for the item types that say more than their title.
fn tool_detail(item: &Value) -> Option<ToolDetail> {
    let text = |key: &str| item.get(key).and_then(Value::as_str).map(str::to_owned);
    let json_text = |key: &str| {
        item.get(key)
            .filter(|v| !v.is_null())
            .map(|v| match v.as_str() {
                Some(s) => s.to_owned(),
                None => serde_json::to_string_pretty(v).unwrap_or_default(),
            })
    };
    let detail = match item.get("type")?.as_str()? {
        "commandExecution" => ToolDetail {
            command: text("command"),
            cwd: text("cwd"),
            exit_code: item
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|c| c as i32),
            duration_ms: item.get("durationMs").and_then(Value::as_u64),
            output: text("aggregatedOutput"),
            ..ToolDetail::default()
        },
        "fileChange" => ToolDetail {
            changes: item
                .get("changes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    Some(FileChange {
                        path: c.get("path")?.as_str()?.to_owned(),
                        kind: change_kind(c.get("kind")),
                        diff: c
                            .get("diff")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                })
                .collect(),
            ..ToolDetail::default()
        },
        "mcpToolCall" | "dynamicToolCall" | "collabAgentToolCall" => ToolDetail {
            arguments: json_text("arguments"),
            result: json_text("result"),
            error: item
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(Value::as_str)
                .map(str::to_owned),
            duration_ms: item.get("durationMs").and_then(Value::as_u64),
            ..ToolDetail::default()
        },
        _ => return None,
    };
    (detail != ToolDetail::default()).then_some(detail)
}

/// `{"type": "update", ...}` or a plain string -> `update`.
fn change_kind(kind: Option<&Value>) -> String {
    match kind {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("update")
            .to_owned(),
        None => "update".to_owned(),
    }
}

fn item_status(item: &Value) -> Option<ToolStatus> {
    match item.get("status")?.as_str()? {
        "inProgress" => Some(ToolStatus::InProgress),
        "completed" => Some(ToolStatus::Completed),
        "failed" | "declined" => Some(ToolStatus::Failed),
        _ => None,
    }
}

/// The readable message of a `TurnError`. Upstream errors often arrive as a JSON string
/// with the real message nested inside.
pub(crate) fn error_message(error: &Value) -> String {
    let raw = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown error");
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| raw.to_owned())
}
