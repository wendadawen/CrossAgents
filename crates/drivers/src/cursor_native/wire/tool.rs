//! Cursor's `tool_call` contains a protobuf tool oneof alongside call metadata.

use std::collections::HashMap;

use crossagents_core::driver::{DriverKind, DriverToolEvent, DriverToolIdentity, DriverTurnRef};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{SessionEventKind, ToolDetail};
use serde_json::Value;

#[derive(Debug, Default)]
pub(super) struct ToolCalls {
    active: HashMap<DriverToolIdentity, Call>,
}

#[derive(Debug)]
struct Call {
    variant: String,
    kind: &'static str,
    body: Value,
    started_at_ms: Option<u64>,
}

impl Call {
    fn decode(envelope: &Value) -> Option<Self> {
        let mut variants = envelope.as_object()?.iter().filter_map(|(name, body)| {
            Some((name, variant_kind(name)?, body.is_object().then_some(body)?))
        });
        let (variant, kind, body) = variants.next()?;
        // The protobuf oneof allows exactly one tool variant.
        if variants.next().is_some() {
            return None;
        }
        Some(Self {
            variant: variant.clone(),
            kind,
            body: body.clone(),
            started_at_ms: milliseconds(envelope.get("startedAtMs")),
        })
    }
}

impl ToolCalls {
    pub(super) fn events(
        &mut self,
        raw: &Value,
        session_id: Option<&str>,
    ) -> Vec<SessionEventKind> {
        let id = raw["call_id"].as_str().filter(|id| !id.is_empty());
        let reported_session = raw["session_id"].as_str().filter(|id| !id.is_empty());
        let identity = DriverToolIdentity {
            session_id: reported_session.or(session_id).map(str::to_owned),
            turn: if reported_session
                .zip(session_id)
                .is_none_or(|(reported, expected)| reported == expected)
            {
                DriverTurnRef::SerialPrompt
            } else {
                DriverTurnRef::Unknown
            },
            request_id: raw["model_call_id"].as_str().map(str::to_owned),
            call_id: id.map(str::to_owned),
        };
        let started = match raw["subtype"].as_str() {
            Some("started") => true,
            Some("completed") => false,
            _ => {
                return vec![identity.observe(DriverToolEvent::Updated {
                    title: None,
                    lifecycle: Some(ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown {
                            evidence: UnknownEvidence::VendorUnrecognizedOutcome {
                                driver: DriverKind::CursorNative,
                            },
                        },
                    }),
                })];
            }
        };
        let envelope = &raw["tool_call"];
        let call = if started {
            Call::decode(envelope)
        } else {
            self.active
                .remove(&identity)
                .or_else(|| Call::decode(envelope))
        };
        let Some(call) = call else {
            let event = if started {
                DriverToolEvent::Started {
                    title: "Tool".into(),
                    kind: None,
                    lifecycle: ToolLifecycle::Running,
                }
            } else {
                DriverToolEvent::Updated {
                    title: None,
                    lifecycle: Some(ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown {
                            evidence: UnknownEvidence::VendorMissingOutcome {
                                driver: DriverKind::CursorNative,
                            },
                        },
                    }),
                }
            };
            let mut events = vec![identity.observe(event)];
            if let Some(result) = raw.get("result").filter(|result| !result.is_null()) {
                events.push(identity.observe(DriverToolEvent::DetailSnapshot {
                    detail: ToolDetail {
                        result: Some(json_text(result)),
                        ..ToolDetail::default()
                    },
                }));
            }
            return events;
        };
        let current = envelope.get(&call.variant).filter(|body| body.is_object());
        let arguments = call_arguments(&call.body).or_else(|| current.and_then(call_arguments));
        let name = tool_name(&call.variant, &call.body, arguments)
            .or_else(|| current.and_then(|body| tool_name(&call.variant, body, arguments)))
            .unwrap_or(&call.variant);
        let kind = if call.variant == "function"
            && matches!(
                name,
                "run_terminal_cmd" | "run_terminal_command" | "Bash" | "bash" | "shell"
            ) {
            "execute"
        } else {
            call.kind
        };
        let mut detail = ToolDetail::default();
        let result = current
            .and_then(|body| body.get("result"))
            .or_else(|| raw.get("result"));
        let result = result.filter(|value| !value.is_null());
        let failure = result.and_then(failure_payload);
        let mut native_exit_code = None;
        if kind == "execute" {
            let payload = failure
                .or_else(|| result.and_then(|r| r.get("success")))
                .or(result);
            detail.command =
                argument_text(arguments, &["command", "commandLine", "CommandLine", "cmd"])
                    .or_else(|| argument_text(payload, &["command"]))
                    .map(str::to_owned);
            detail.cwd = argument_text(arguments, &["workingDirectory"])
                .or_else(|| argument_text(payload, &["workingDirectory"]))
                .map(str::to_owned);
            native_exit_code = payload
                .and_then(exit_code)
                .or_else(|| result.and_then(exit_code));
            detail.exit_code = native_exit_code;
            detail.output = payload
                .and_then(shell_output)
                .or_else(|| result.and_then(shell_output));
        } else {
            detail.arguments = arguments.map(json_text);
        }
        if detail.output.is_none() {
            detail.result = result.map(json_text);
        }
        let failed = failure.is_some()
            || result.is_some_and(|r| r["is_error"] == true || r["isError"] == true)
            || native_exit_code.is_some_and(|code| code != 0);
        if failed {
            detail.error = result.map(json_text);
        }
        detail.duration_ms = milliseconds(envelope.get("completedAtMs")).and_then(|end| {
            end.checked_sub(
                call.started_at_ms
                    .or_else(|| milliseconds(envelope.get("startedAtMs")))?,
            )
        });
        let title = tool_title(name, kind, arguments, detail.command.as_deref());
        let driver = DriverKind::CursorNative;
        let lifecycle = if started {
            ToolLifecycle::Running
        } else {
            let outcome = if let Some(code) = native_exit_code.and_then(std::num::NonZeroI32::new) {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorExit { driver, code },
                }
            } else if result.is_some_and(|r| {
                r.get("rejected").is_some_and(|v| !v.is_null())
                    || r.get("permissionDenied").is_some_and(|v| !v.is_null())
            }) {
                ToolOutcome::Refused {
                    evidence: RefusalEvidence::VendorDeclined { driver },
                }
            } else if failed {
                ToolOutcome::Failed {
                    evidence: if call.variant == "mcpToolCall" {
                        FailureEvidence::VendorMcpError { driver }
                    } else {
                        FailureEvidence::VendorFailed { driver }
                    },
                }
            } else if native_exit_code == Some(0) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorExitZero { driver },
                }
            } else if result.is_some_and(|r| {
                r.get("success").is_some_and(|v| !v.is_null())
                    || r["is_error"] == false
                    || r["isError"] == false
            }) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorCompleted { driver },
                }
            } else {
                ToolOutcome::Unknown {
                    evidence: if result.is_none() {
                        UnknownEvidence::VendorMissingOutcome { driver }
                    } else {
                        UnknownEvidence::VendorUnrecognizedOutcome { driver }
                    },
                }
            };
            ToolLifecycle::Terminal { outcome }
        };
        let event = if started {
            if identity.call_id.is_some()
                && identity.session_id.is_some()
                && identity.turn == DriverTurnRef::SerialPrompt
            {
                self.active.insert(identity.clone(), call);
            }
            DriverToolEvent::Started {
                title,
                kind: Some(kind.into()),
                lifecycle,
            }
        } else {
            DriverToolEvent::Updated {
                title: Some(title),
                lifecycle: Some(lifecycle),
            }
        };
        vec![
            identity.observe(event),
            identity.observe(DriverToolEvent::DetailSnapshot { detail }),
        ]
    }
}

// Named oneof fields from the CLI protocol (including the documented write call
// and function form). Metadata and future unrelated fields cannot be candidates.
fn variant_kind(variant: &str) -> Option<&'static str> {
    Some(match variant {
        "readToolCall" => "read",
        "editToolCall" | "writeToolCall" => "edit",
        "shellToolCall" | "runTerminalCommand" | "run_terminal_command" => "execute",
        "function"
        | "aiAttributionToolCall"
        | "applyAgentDiffToolCall"
        | "askQuestionToolCall"
        | "awaitToolCall"
        | "communicateUpdateToolCall"
        | "computerUseToolCall"
        | "createGoalToolCall"
        | "createPlanToolCall"
        | "deleteToolCall"
        | "fetchToolCall"
        | "generateImageToolCall"
        | "generateVideoToolCall"
        | "getMcpToolsToolCall"
        | "globToolCall"
        | "grepToolCall"
        | "listMcpResourcesToolCall"
        | "lsToolCall"
        | "mcpToolCall"
        | "partialToolCall"
        | "readLintsToolCall"
        | "readMcpResourceToolCall"
        | "readTodosToolCall"
        | "recordScreenToolCall"
        | "reflectToolCall"
        | "replaceEnvToolCall"
        | "reportBugfixResultsToolCall"
        | "semSearchToolCall"
        | "setupVmEnvironmentToolCall"
        | "startGrindExecutionToolCall"
        | "startGrindPlanningToolCall"
        | "switchModeToolCall"
        | "taskToolCall"
        | "truncatedToolCall"
        | "updateGoalToolCall"
        | "updateTodosToolCall"
        | "webFetchToolCall"
        | "webSearchToolCall"
        | "writeShellStdinToolCall" => "other",
        _ => return None,
    })
}

fn call_arguments(body: &Value) -> Option<&Value> {
    body.get("args")
        .or_else(|| body.get("arguments"))
        .filter(|a| !a.is_null())
}

fn tool_name<'a>(variant: &str, body: &'a Value, arguments: Option<&'a Value>) -> Option<&'a str> {
    match variant {
        "function" => body["name"].as_str(),
        "mcpToolCall" => argument_text(arguments, &["toolName", "name"]),
        _ => None,
    }
}

fn tool_title(name: &str, kind: &str, arguments: Option<&Value>, command: Option<&str>) -> String {
    if let Some(command) = command {
        return command.lines().next().unwrap_or(command).trim().into();
    }
    if let Some(path) = argument_text(arguments, &["path", "targetFile", "file_path"]) {
        match kind {
            "read" => return format!("Read {path}"),
            "edit" => return format!("Edit {path}"),
            _ => {}
        }
    }
    name.into()
}

fn argument_text<'a>(arguments: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    let arguments = arguments?;
    keys.iter()
        .filter_map(|key| arguments.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|value| !value.is_empty())
}

// These are the negative arms of Cursor's tool result oneofs, in particular
// ShellToolResult.failure, which carries the same output/exit fields as success.
fn failure_payload(result: &Value) -> Option<&Value> {
    [
        "error",
        "failure",
        "timeout",
        "rejected",
        "spawnError",
        "permissionDenied",
    ]
    .iter()
    .filter_map(|key| result.get(*key))
    .find(|value| !value.is_null())
}

fn exit_code(payload: &Value) -> Option<i32> {
    payload
        .get("exitCode")
        .or_else(|| payload.get("exit_code"))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
}

fn shell_output(payload: &Value) -> Option<String> {
    if let Some(output) = payload["interleavedOutput"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        return Some(output.into());
    }
    let stdout = payload["stdout"]
        .as_str()
        .or_else(|| payload["output"].as_str());
    let stderr = payload["stderr"].as_str();
    match (stdout, stderr) {
        (Some(stdout), Some(stderr)) => Some(format!("{stdout}{stderr}")),
        (Some(output), None) | (None, Some(output)) => Some(output.into()),
        (None, None) => payload["interleavedOutput"].as_str().map(str::to_owned),
    }
}

fn milliseconds(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn json_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}
