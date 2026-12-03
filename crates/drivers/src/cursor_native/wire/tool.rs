//! Cursor's `tool_call` contains a protobuf tool oneof alongside call metadata.

use std::collections::HashMap;

use crossagents_core::{SessionEventKind, ToolDetail, ToolStatus};
use serde_json::Value;

#[derive(Debug, Default)]
pub(super) struct ToolCalls {
    active: HashMap<String, Call>,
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
    pub(super) fn events(&mut self, raw: &Value) -> Vec<SessionEventKind> {
        let Some(id) = raw["call_id"].as_str() else {
            return vec![];
        };
        let started = match raw["subtype"].as_str() {
            Some("started") => true,
            Some("completed") => false,
            _ => return vec![],
        };
        let envelope = &raw["tool_call"];
        let call = if started {
            Call::decode(envelope)
        } else {
            // `call_id` is the stream identity. The completion may omit the
            // arguments or even the entire oneof payload.
            self.active.remove(id).or_else(|| Call::decode(envelope))
        };
        let Some(call) = call else {
            return vec![];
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
        let failure = result.and_then(failure_payload);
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
            detail.exit_code = payload
                .and_then(exit_code)
                .or_else(|| result.and_then(exit_code));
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
            || detail.exit_code.is_some_and(|code| code != 0);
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
        let status = if started {
            ToolStatus::InProgress
        } else if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Completed
        };
        let mcp_rejected = !started
            && call.variant == "mcpToolCall"
            && detail
                .error
                .as_deref()
                .is_some_and(|error| error.contains("User rejected MCP"));
        let event = if started {
            self.active.insert(id.into(), call);
            SessionEventKind::ToolCall {
                tool_call_id: id.into(),
                title,
                kind: Some(kind.into()),
                status,
            }
        } else {
            SessionEventKind::ToolCallUpdated {
                tool_call_id: id.into(),
                title: Some(title),
                status: Some(status),
            }
        };
        let mut events = vec![
            event,
            SessionEventKind::ToolDetail {
                tool_call_id: id.into(),
                detail,
            },
        ];
        if mcp_rejected {
            events.push(SessionEventKind::Warning {
                message: "Cursor reported 'User rejected MCP'. Headless Cursor has no per-tool approval callback. The tool call did not complete.".into(),
            });
        }
        events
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
