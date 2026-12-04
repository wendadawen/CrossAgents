//! Cursor NDJSON, as documented at https://cursor.com/docs/cli/reference/output-format.
//! Only timestamped assistant deltas without `model_call_id` contain new text.

use std::path::Path;

use crossagents_core::{OutputStream, SessionEvent, SessionEventKind, StopReason};
use serde_json::Value;

use crate::stream_turn::TextEmissionTracker;

mod tool;
use tool::ToolCalls;

pub(crate) struct ChatArgs<'a> {
    pub session_id: &'a str,
    pub cwd: &'a Path,
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub bypass: bool,
    pub plugin: Option<&'a Path>,
}

pub(crate) fn chat_args(args: &ChatArgs<'_>) -> Vec<String> {
    let mut out = vec![
        "-p".into(),
        "--output-format=stream-json".into(),
        "--stream-partial-output".into(),
        format!("--resume={}", args.session_id),
    ];
    if let Some(model) = args.model.filter(|m| !m.is_empty()) {
        out.push(format!("--model={model}"));
    }
    if args.bypass {
        out.push("--force".into());
    } else {
        out.push("--trust".into());
        out.push("--sandbox=enabled".into());
    }
    out.push(format!("--workspace={}", args.cwd.display()));
    if let Some(plugin) = args.plugin {
        out.push(format!("--plugin-dir={}", plugin.display()));
        out.push("--approve-mcps".into());
    }
    // The prompt is positional; terminate option parsing even when it begins with '-'.
    out.push("--".into());
    out.push(args.prompt.into());
    out
}

#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Events(Vec<SessionEvent>),
    Text(String),
    Skip,
}

#[derive(Debug, Default)]
pub(crate) struct Turn {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub request_id: Option<String>,
    pub stop_reason: Option<StopReason>,
    /// Raw `usage` object from the terminal `result` event. Present in both
    /// installed CLI versions; the per-turn token source in headless mode.
    pub usage: Option<Value>,
    text_emitted: TextEmissionTracker,
    tools: ToolCalls,
}

impl Turn {
    pub(crate) fn for_session(session_id: String) -> Self {
        Self {
            session_id: Some(session_id),
            ..Self::default()
        }
    }

    pub(crate) fn line(&mut self, line: &str) -> Line {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            return Line::Skip;
        }
        let Ok(raw) = serde_json::from_str::<Value>(line) else {
            return Line::Text(line.to_owned());
        };
        let mut events = Vec::new();
        match raw["type"].as_str().unwrap_or_default() {
            "system" if raw["subtype"] == "init" => {
                if self.session_id.is_none() {
                    self.session_id = text(&raw, "session_id");
                }
                self.cwd = text(&raw, "cwd");
                self.model = text(&raw, "model");
            }
            "assistant"
                if raw.get("timestamp_ms").is_some() && raw.get("model_call_id").is_none() =>
            {
                if emit_assistant_content(&raw, &mut events) {
                    self.text_emitted.mark_emitted();
                }
            }
            "assistant" if !self.text_emitted.has_emitted() => {
                // Fallback for models (e.g. Grok 4.7) that omit `timestamp_ms` or emit only
                // a `model_call_id` assistant payload without prior streaming deltas.
                if emit_assistant_content(&raw, &mut events) {
                    self.text_emitted.mark_emitted();
                }
            }
            "tool_call" => events = self.tools.events(&raw, self.session_id.as_deref()),
            "result" => {
                self.session_id = text(&raw, "session_id").or(self.session_id.take());
                self.request_id = text(&raw, "request_id");
                let failed = raw["is_error"].as_bool().unwrap_or(false);
                self.stop_reason = Some(if failed {
                    StopReason::Error
                } else {
                    StopReason::EndTurn
                });
                if failed {
                    events.push(SessionEventKind::Error {
                        message: text(&raw, "result")
                            .unwrap_or_else(|| "Cursor reported an error".into()),
                    });
                } else if let Some(fallback) =
                    self.text_emitted.take_fallback(raw["result"].as_str())
                {
                    events.push(SessionEventKind::Output {
                        stream: OutputStream::Text,
                        text: fallback.into(),
                    });
                }
                // `result` repeats all deltas; `duration_ms` is not token usage,
                // but `usage` carries the turn's token counts in both versions.
                self.usage = raw.get("usage").filter(|u| u.is_object()).cloned();
            }
            _ => {}
        }
        if events.is_empty() {
            Line::Skip
        } else {
            Line::Events(
                events
                    .into_iter()
                    .map(|kind| SessionEvent::with_raw(kind, raw.clone()))
                    .collect(),
            )
        }
    }
}

fn emit_assistant_content(raw: &Value, events: &mut Vec<SessionEventKind>) -> bool {
    let mut emitted = false;
    for content in raw["message"]["content"].as_array().into_iter().flatten() {
        if let Some(text) = content["text"].as_str().filter(|s| !s.is_empty()) {
            events.push(SessionEventKind::Output {
                stream: OutputStream::Text,
                text: text.into(),
            });
            emitted = true;
        }
    }
    emitted
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossagents_core::driver::{DriverKind, DriverToolEvent, DriverToolObservation};
    use crossagents_core::tool_lifecycle::{
        FailureEvidence, RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome,
        UnknownEvidence,
    };

    fn tool_observation(kind: &SessionEventKind) -> &DriverToolObservation {
        let SessionEventKind::ToolObserved { observation } = kind else {
            panic!("expected tool observation");
        };
        observation
    }
    use serde_json::json;

    fn output(line: Line) -> String {
        match line {
            Line::Events(events) => events
                .into_iter()
                .filter_map(|e| match e.kind {
                    SessionEventKind::Output {
                        stream: OutputStream::Text,
                        text,
                    } => Some(text),
                    _ => None,
                })
                .collect(),
            _ => String::new(),
        }
    }

    #[test]
    fn init_and_result_from_official_ndjson() {
        let mut turn = Turn::default();
        assert_eq!(turn.line(r#"{"type":"system","subtype":"init","apiKeySource":"login","cwd":"/Users/user/project","session_id":"c6b62c6f-7ead-4fd6-9922-e952131177ff","model":"Claude 4 Sonnet","permissionMode":"default"}"#), Line::Skip);
        assert_eq!(turn.cwd.as_deref(), Some("/Users/user/project"));
        assert_eq!(turn.model.as_deref(), Some("Claude 4 Sonnet"));
        assert_eq!(
            turn.session_id.as_deref(),
            Some("c6b62c6f-7ead-4fd6-9922-e952131177ff")
        );
        assert_eq!(
            output(turn.line(r#"{"type":"result","subtype":"success","duration_ms":5234,"duration_api_ms":5234,"is_error":false,"result":"all text","session_id":"chat","request_id":"request"}"#)),
            "all text"
        );
        assert_eq!(turn.stop_reason, Some(StopReason::EndTurn));
        assert_eq!(turn.session_id.as_deref(), Some("chat"));
        assert_eq!(turn.request_id.as_deref(), Some("request"));
        assert!(
            matches!(turn.line(r#"{"type":"result","is_error":true,"result":"failed"}"#), Line::Events(e) if matches!(&e[0].kind, SessionEventKind::Error { message } if message == "failed"))
        );
        assert_eq!(turn.stop_reason, Some(StopReason::Error));
    }

    #[test]
    fn result_captures_usage_object_but_not_duration() {
        // Both installed CLI versions embed a `usage` object in the terminal
        // `result` event. It is the headless token source; `duration_ms` alone
        // must not be mistaken for usage.
        let mut with_usage = Turn::default();
        assert_eq!(
            output(with_usage.line(r#"{"type":"result","subtype":"success","duration_ms":5234,"duration_api_ms":5234,"is_error":false,"result":"ok","session_id":"chat","usage":{"inputTokens":7730,"outputTokens":22,"cacheReadTokens":3968,"cacheWriteTokens":0,"reasoningTokens":21}}"#)),
            "ok"
        );
        let usage = with_usage.usage.expect("usage captured");
        assert_eq!(usage["inputTokens"], json!(7730));
        assert_eq!(usage["outputTokens"], json!(22));
        assert_eq!(usage["cacheReadTokens"], json!(3968));
        assert_eq!(usage["cacheWriteTokens"], json!(0));

        let mut without_usage = Turn::default();
        assert_eq!(
            output(without_usage.line(r#"{"type":"result","subtype":"success","duration_ms":5234,"is_error":false,"result":"ok","session_id":"chat"}"#)),
            "ok"
        );
        assert!(without_usage.usage.is_none());
    }

    #[test]
    fn three_assistant_forms_only_delta_emits_text() {
        let mut turn = Turn::default();
        assert_eq!(output(turn.line(r#"{"type":"assistant","timestamp_ms":1,"message":{"content":[{"type":"text","text":"new"}]}}"#)), "new");
        assert_eq!(turn.line(r#"{"type":"assistant","timestamp_ms":2,"model_call_id":"m","message":{"content":[{"type":"text","text":"new"}]}}"#), Line::Skip);
        assert_eq!(
            turn.line(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"new"}]}}"#
            ),
            Line::Skip
        );
    }

    #[test]
    fn read_write_and_function_preserve_arguments_and_results() {
        let mut turn = Turn::for_session("session-1".into());
        for (variant, args, result) in [
            (
                "readToolCall",
                json!({"path":"README.md"}),
                json!({"success":{"content":"# Project","totalLines":54,"totalChars":1254,"isEmpty":false,"exceededLimit":false}}),
            ),
            (
                "writeToolCall",
                json!({"path":"summary.txt","fileText":"# README Summary","toolCallId":"id"}),
                json!({"success":{"path":"/Users/user/project/summary.txt","linesCreated":19,"fileSize":942}}),
            ),
            (
                "function",
                json!("{\"query\":\"abc\"}"),
                json!({"success":"ok"}),
            ),
        ] {
            let mut body = json!({"args": args});
            if variant == "function" {
                body = json!({"name":"search","arguments":args});
            }
            let started = json!({"type":"tool_call","subtype":"started","call_id":"id","tool_call":{variant:body.clone()}});
            assert!(
                matches!(turn.line(&started.to_string()), Line::Events(e) if matches!(&tool_observation(&e[0].kind).event, DriverToolEvent::Started { lifecycle: ToolLifecycle::Running, .. }))
            );
            body["result"] = result.clone();
            let completed = json!({"type":"tool_call","subtype":"completed","call_id":"id","tool_call":{variant:body}});
            let Line::Events(events) = turn.line(&completed.to_string()) else {
                panic!("tool events");
            };
            assert!(matches!(
                &tool_observation(&events[0].kind).event,
                DriverToolEvent::Updated {
                    lifecycle: Some(ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Succeeded { .. }
                    }),
                    ..
                }
            ));
            let DriverToolEvent::DetailSnapshot { detail } =
                &tool_observation(&events[1].kind).event
            else {
                panic!("detail");
            };
            assert_eq!(
                detail.arguments,
                Some(
                    args.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| args.to_string())
                )
            );
            assert_eq!(detail.result, Some(result.to_string()));
        }
    }

    #[test]
    fn whole_stream_never_repeats_flushes_or_result() {
        let lines = [
            r#"{"type":"assistant","timestamp_ms":1,"message":{"content":[{"text":"I'll read "},{"text":"README.md."}]}}"#,
            r#"{"type":"assistant","timestamp_ms":2,"model_call_id":"m","message":{"content":[{"text":"I'll read README.md."}]}}"#,
            r#"{"type":"tool_call","subtype":"started","call_id":"id","tool_call":{"readToolCall":{"args":{"path":"README.md"}}}}"#,
            r##"{"type":"tool_call","subtype":"completed","call_id":"id","tool_call":{"readToolCall":{"args":{"path":"README.md"},"result":{"success":{"content":"# Project"}}}}}"##,
            r#"{"type":"assistant","timestamp_ms":3,"message":{"content":[{"text":" Done!"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"text":"I'll read README.md. Done!"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1234,"result":"I'll read README.md. Done!"}"#,
        ];
        let mut turn = Turn::for_session("session-1".into());
        let text: String = lines
            .into_iter()
            .map(|line| output(turn.line(line)))
            .collect();
        assert_eq!(text, "I'll read README.md. Done!");
        assert_eq!(turn.stop_reason, Some(StopReason::EndTurn));
    }

    #[test]
    fn shell_tool_call_extracts_command_output_and_exit_code() {
        let mut turn = Turn::for_session("session-1".into());
        let started = json!({
            "type": "tool_call",
            "subtype": "started",
            "call_id": "sh-1",
            "tool_call": { "shellToolCall": { "args": { "command": "cargo test" } }, "startedAtMs": "1796270000000" }
        });
        let Line::Events(ev) = turn.line(&started.to_string()) else {
            panic!("started events");
        };
        assert!(matches!(
            &tool_observation(&ev[0].kind).event,
            DriverToolEvent::Started { title, kind: Some(k), .. }
            if title == "cargo test" && k == "execute"
        ));
        let completed = json!({
            "type": "tool_call",
            "subtype": "completed",
            "call_id": "sh-1",
            "tool_call": {
                "completedAtMs": "1796270001000",
                "shellToolCall": {
                    "args": { "command": "cargo test" },
                    "result": { "success": { "stdout": "ok\n", "exitCode": 0 } }
                },
                "startedAtMs": "1796270000000"
            }
        });
        let Line::Events(ev) = turn.line(&completed.to_string()) else {
            panic!("completed events");
        };
        assert!(matches!(
            tool_observation(&ev[0].kind),
            DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(title), lifecycle: Some(ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { evidence: SuccessEvidence::VendorExitZero { .. } } }) } }
            if identity.call_id.as_deref() == Some("sh-1") && title == "cargo test"
        ));
        let DriverToolEvent::DetailSnapshot { detail } = &tool_observation(&ev[1].kind).event
        else {
            panic!("detail");
        };
        assert_eq!(detail.command.as_deref(), Some("cargo test"));
        assert_eq!(detail.output.as_deref(), Some("ok\n"));
        assert_eq!(detail.exit_code, Some(0));
    }

    // Captured from the signed-in 2026.12.02-8b70b6c CLI with a temporary
    // fixture workspace. Paths and IDs are anonymized, tool timestamps are
    // normalized to event timestamps and verbose unrelated shell args omitted.
    const TOOL_CALLS: &str = include_str!("wire/fixtures/cursor_2026_12_02_tool_calls.ndjson");

    fn replay_tool_calls(lines: impl Iterator<Item = impl AsRef<str>>) -> Vec<SessionEventKind> {
        let mut turn = Turn::for_session("session-1".into());
        lines
            .flat_map(|line| {
                let Line::Events(events) = turn.line(line.as_ref()) else {
                    panic!("expected tool events for {}", line.as_ref());
                };
                assert_eq!(events.len(), 2);
                events.into_iter().map(|event| event.kind)
            })
            .collect()
    }

    #[test]
    fn current_cli_tool_call_replay_preserves_identity_title_status_and_results() {
        let events = replay_tool_calls(TOOL_CALLS.lines());
        assert_eq!(events.len(), 12);
        for (pair, (id, title, kind, status, duration)) in events.as_chunks::<4>().0.iter().zip([
            ("read-1", "Read /fixture/fixture.txt", "read", true, 186),
            (
                "shell-1",
                "printf cursor-event-fixture",
                "execute",
                true,
                2267,
            ),
            (
                "shell-2",
                "ls nonexistent-cursor-fixture",
                "execute",
                false,
                165,
            ),
        ]) {
            assert!(
                matches!(
                    tool_observation(&pair[0]),
                    DriverToolObservation { identity, event: DriverToolEvent::Started { title: actual, kind: Some(actual_kind), lifecycle: ToolLifecycle::Running } }
                    if identity.call_id.as_deref() == Some(id) && actual == title && actual_kind == kind
                ),
                "{:?}",
                pair[0]
            );
            assert!(matches!(
                tool_observation(&pair[1]),
                DriverToolObservation { identity, event: DriverToolEvent::DetailSnapshot { .. } } if identity.call_id.as_deref() == Some(id)
            ));
            assert!(
                matches!(
                    tool_observation(&pair[2]),
                    DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(actual), lifecycle: Some(ToolLifecycle::Terminal { outcome }) } }
                    if identity.call_id.as_deref() == Some(id) && actual == title && (matches!(outcome, ToolOutcome::Succeeded { .. }) == status)
                ),
                "{:?}",
                pair[2]
            );
            let DriverToolObservation {
                identity,
                event: DriverToolEvent::DetailSnapshot { detail },
            } = tool_observation(&pair[3])
            else {
                panic!("missing completion detail");
            };
            assert_eq!(identity.call_id.as_deref(), Some(id));
            assert_eq!(detail.duration_ms, Some(duration));
            if kind == "read" {
                let arguments: Value =
                    serde_json::from_str(detail.arguments.as_deref().unwrap()).unwrap();
                let result: Value =
                    serde_json::from_str(detail.result.as_deref().unwrap()).unwrap();
                assert_eq!(arguments["path"], "/fixture/fixture.txt");
                assert_eq!(result["success"]["content"], "fixture text\n");
                assert!(detail.error.is_none());
            } else {
                assert_eq!(detail.command.as_deref(), Some(title));
                assert_eq!(detail.cwd.as_deref(), Some("/fixture"));
                if !status {
                    assert_eq!(detail.exit_code, Some(1));
                    assert_eq!(
                        detail.output.as_deref(),
                        Some("ls: nonexistent-cursor-fixture: No such file or directory\n")
                    );
                    let error: Value =
                        serde_json::from_str(detail.error.as_deref().unwrap()).unwrap();
                    assert_eq!(error["failure"]["exitCode"], 1);
                } else {
                    assert_eq!(detail.exit_code, Some(0));
                    assert_eq!(detail.output.as_deref(), Some("cursor-event-fixture"));
                    assert!(detail.error.is_none());
                }
            }
        }
    }

    #[test]
    fn tool_envelope_field_order_and_unknown_fields_do_not_change_events() {
        let original = replay_tool_calls(TOOL_CALLS.lines());
        let changed = replay_tool_calls(TOOL_CALLS.lines().map(|line| {
            // Serde sorts object keys by default. In addition, place a future
            // object field before the actual tool, even if it looks tool-like.
            let mut raw: Value = serde_json::from_str(line).unwrap();
            raw["tool_call"]["aFutureToolCall"] =
                json!({"args":{"path":"wrong"},"result":{"error":"wrong"}});
            raw["tool_call"]["zFutureMetadata"] = json!([1, 2, 3]);
            raw["tool_call"]["toolCallId"] = json!("unrelated-nested-id");
            raw.to_string()
        }));
        assert_eq!(changed, original);
    }

    #[test]
    fn completion_reuses_started_call_when_payload_is_partial() {
        let mut turn = Turn::for_session("session-1".into());
        assert!(matches!(turn.line(r#"{"type":"tool_call","subtype":"started","call_id":"id","tool_call":{"shellToolCall":{"args":{"command":"printf test"}},"startedAtMs":"100"}}"#), Line::Events(_)));
        let Line::Events(events) = turn.line(r#"{"type":"tool_call","subtype":"completed","call_id":"id","tool_call":{"hookAdditionalContexts":[],"completedAtMs":"150","shellToolCall":{"result":{"failure":{"exitCode":2,"stdout":"partial\n","stderr":"error\n"}}}}}"#) else {
            panic!("completion events");
        };
        assert!(matches!(tool_observation(&events[0].kind),
            DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(title), lifecycle: Some(ToolLifecycle::Terminal { outcome: ToolOutcome::Failed { evidence: FailureEvidence::VendorExit { .. } } }) } }
            if identity.call_id.as_deref() == Some("id") && title == "printf test"));
        let DriverToolEvent::DetailSnapshot { detail } = &tool_observation(&events[1].kind).event
        else {
            panic!("detail")
        };
        assert_eq!(detail.command.as_deref(), Some("printf test"));
        assert_eq!(detail.exit_code, Some(2));
        assert_eq!(detail.output.as_deref(), Some("partial\nerror\n"));
        assert_eq!(detail.duration_ms, Some(50));
        let Line::Events(unknown_start) = turn.line(r#"{"type":"tool_call","subtype":"started","call_id":"other","tool_call":{"startedAtMs":"100","hookAdditionalContexts":[],"aFutureToolCall":{"args":{}}}}"#) else { panic!("unknown start"); };
        assert!(matches!(
            tool_observation(&unknown_start[0].kind).event,
            DriverToolEvent::Started { kind: None, .. }
        ));
        let Line::Events(orphan) = turn.line(r#"{"type":"tool_call","subtype":"completed","call_id":"id","tool_call":{"completedAtMs":"250"}}"#) else { panic!("orphan"); };
        assert!(matches!(
            tool_observation(&orphan[0].kind).event,
            DriverToolEvent::Updated {
                lifecycle: Some(ToolLifecycle::Terminal {
                    outcome: ToolOutcome::Unknown { .. }
                }),
                ..
            }
        ));
    }

    #[test]
    fn shell_rejection_timeout_and_execution_errors_have_distinct_evidence() {
        for (variant, result) in [
            ("timeout", json!({"timeoutMs": 30000})),
            ("rejected", json!({"reason": "rejected"})),
            ("spawnError", json!({"error": "spawn failed"})),
            ("permissionDenied", json!({"error": "permission denied"})),
        ] {
            let mut turn = Turn::for_session("session-1".into());
            let event = json!({"type":"tool_call","subtype":"completed","call_id":"sh-1","tool_call":{
                "shellToolCall":{"args":{"command":"printf fixture"},"result":{variant:result}},
                "completedAtMs":"200"
            }});
            let Line::Events(events) = turn.line(&event.to_string()) else {
                panic!("tool events")
            };
            assert!(
                matches!(tool_observation(&events[0].kind),
                DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(title), lifecycle: Some(ToolLifecycle::Terminal { outcome }) } }
                if identity.call_id.as_deref() == Some("sh-1") && title == "printf fixture" && match variant {
                    "rejected" | "permissionDenied" => matches!(outcome, ToolOutcome::Refused { evidence: RefusalEvidence::VendorDeclined { .. } }),
                    _ => matches!(outcome, ToolOutcome::Failed { evidence: FailureEvidence::VendorFailed { .. } }),
                }),
                "{variant}: {:?}",
                events[0]
            );
            let DriverToolEvent::DetailSnapshot { detail } =
                &tool_observation(&events[1].kind).event
            else {
                panic!("detail")
            };
            assert_eq!(detail.exit_code, None);
            assert_eq!(detail.error.as_deref(), detail.result.as_deref());
            assert!(detail.error.as_deref().unwrap().contains(variant));
        }
    }

    #[test]
    fn mcp_title_and_args_survive_metadata_only_completion() {
        let mut turn = Turn::for_session("session-1".into());
        let Line::Events(started) = turn.line(r#"{"type":"tool_call","subtype":"started","call_id":"mcp-1","tool_call":{"mcpToolCall":{"args":{"toolName":"probe_ping","providerIdentifier":"probe","args":{"q":"fixture"}}},"startedAtMs":"100"}}"#) else { panic!("started"); };
        assert!(
            matches!(&tool_observation(&started[0].kind).event, DriverToolEvent::Started { title, .. } if title == "probe_ping")
        );
        let Line::Events(completed) = turn.line(r#"{"type":"tool_call","subtype":"completed","call_id":"mcp-1","tool_call":{"completedAtMs":"120"},"result":{"error":{"message":"failed"}}}"#) else { panic!("completed"); };
        assert!(
            matches!(tool_observation(&completed[0].kind), DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(title), lifecycle: Some(ToolLifecycle::Terminal { outcome: ToolOutcome::Failed { evidence: FailureEvidence::VendorMcpError { .. } } }) } } if identity.call_id.as_deref() == Some("mcp-1") && title == "probe_ping")
        );
        let DriverToolEvent::DetailSnapshot { detail } =
            &tool_observation(&completed[1].kind).event
        else {
            panic!("detail");
        };
        assert!(detail.arguments.as_deref().unwrap().contains("fixture"));
        assert!(detail.result.as_deref().unwrap().contains("failed"));
        assert!(detail.error.as_deref().unwrap().contains("failed"));
        assert_eq!(detail.duration_ms, Some(20));
    }

    #[test]
    fn tool_completion_without_result_observes_unknown_and_keeps_wire_scope() {
        let mut turn = Turn::for_session("session-1".into());
        let Line::Events(events) = turn.line(r#"{"type":"tool_call","subtype":"completed","session_id":"other-session","model_call_id":"model","call_id":"id","tool_call":{"shellToolCall":{"args":{"command":"echo result"}}}}"#) else { panic!("completion"); };
        let observation = tool_observation(&events[0].kind);
        assert_eq!(
            observation.identity.session_id.as_deref(),
            Some("other-session")
        );
        assert_eq!(
            observation.identity.turn,
            crossagents_core::driver::DriverTurnRef::Unknown
        );
        assert_eq!(observation.identity.request_id.as_deref(), Some("model"));
        assert_eq!(observation.identity.call_id.as_deref(), Some("id"));
        assert!(matches!(
            observation.event,
            DriverToolEvent::Updated {
                lifecycle: Some(ToolLifecycle::Terminal {
                    outcome: ToolOutcome::Unknown {
                        evidence: UnknownEvidence::VendorMissingOutcome {
                            driver: DriverKind::CursorNative
                        },
                    }
                }),
                ..
            }
        ));
    }

    #[test]
    fn mcp_error_prose_does_not_establish_refusal() {
        let mut turn = Turn::for_session("session-1".into());
        let Line::Events(events) = turn.line(r#"{"type":"tool_call","subtype":"completed","call_id":"mcp-1","tool_call":{"mcpToolCall":{"args":{"toolName":"probe_ping"},"result":{"error":{"message":"User rejected MCP"}}}}}"#) else { panic!("tool completion"); };
        assert!(matches!(
            &tool_observation(&events[0].kind).event,
            DriverToolEvent::Updated {
                lifecycle: Some(ToolLifecycle::Terminal {
                    outcome: ToolOutcome::Failed {
                        evidence: FailureEvidence::VendorMcpError { .. }
                    }
                }),
                ..
            }
        ));
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn non_timestamped_assistant_and_result_only_turns_emit_fallback_without_duplication() {
        // Case 1: Grok-like non-timestamped assistant followed by result -> emits once.
        let mut turn = Turn::for_session("session-1".into());
        assert_eq!(
            output(turn.line(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"grok reply"}]}}"#)),
            "grok reply"
        );
        assert_eq!(
            turn.line(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"grok reply"}"#
            ),
            Line::Skip
        );
        assert_eq!(turn.stop_reason, Some(StopReason::EndTurn));

        // Case 2: `model_call_id` assistant without prior deltas -> emits once, skips summary & result.
        let mut turn = Turn::for_session("session-1".into());
        assert_eq!(
            output(turn.line(r#"{"type":"assistant","timestamp_ms":1,"model_call_id":"m1","message":{"content":[{"type":"text","text":"call flush"}]}}"#)),
            "call flush"
        );
        assert_eq!(
            turn.line(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"call flush"}]}}"#),
            Line::Skip
        );
        assert_eq!(
            turn.line(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"call flush"}"#
            ),
            Line::Skip
        );

        // Case 3: Result-only turn with non-empty text emits fallback; empty result skips.
        let mut turn = Turn::for_session("session-1".into());
        assert_eq!(
            output(turn.line(r#"{"type":"result","subtype":"success","is_error":false,"result":"only in result"}"#)),
            "only in result"
        );
        let mut empty_result = Turn::default();
        assert_eq!(
            empty_result
                .line(r#"{"type":"result","subtype":"success","is_error":false,"result":""}"#),
            Line::Skip
        );
        assert_eq!(empty_result.stop_reason, Some(StopReason::EndTurn));
    }

    #[test]
    fn error_result_emits_error_and_never_text_fallback() {
        let mut turn = Turn::for_session("session-1".into());
        let Line::Events(events) = turn.line(
            r#"{"type":"result","subtype":"error","is_error":true,"result":"quota exceeded"}"#,
        ) else {
            panic!("expected error event");
        };
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0].kind,
            SessionEventKind::Error { message } if message == "quota exceeded"
        ));
        assert_eq!(turn.stop_reason, Some(StopReason::Error));
    }
}
