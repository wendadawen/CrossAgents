use serde_json::{Value, json};

use super::flavor::{Flavor, Launch, Start, launch_settings};

pub(crate) fn args(launch: &Launch, start: &Start, flavor: Flavor) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    if flavor != Flavor::Qoder {
        args.push("--verbose".into());
    }
    args.push("--include-partial-messages".into());
    args.push("--setting-sources".into());
    args.push(launch.setting_sources.clone());
    // `--settings` merges over every settings file the CLI read, naming only these keys:
    // - `--setting-sources project,local` keeps the user's own files out, but the project's
    //   settings.json is one of them and may carry hooks, so hooks go off unless allowed;
    // - the user's own files (where a person turns attribution off) are not read, so Claude
    //   Code would sign every commit and pull request it writes: work in the person's
    //   repository is theirs, and it carries no tool's name.
    if let Some(settings) = launch_settings(launch.allow_hooks, flavor) {
        args.extend(["--settings".to_owned(), settings]);
    }
    // Only `--mcp-config` counts, so nothing from the CLI's own settings arrives with the
    // session. Claude Code and Qoder need that; CodeBuddy reads its own `mcp.json` and loading
    // it twice would start those servers twice.
    // NOTE: `qodercli >= 1.1.101` rejects `--permission-prompt-tool stdio` when combined with
    // `--input-format stream-json`, so only Claude Code receives that flag.
    if matches!(flavor, Flavor::Claude | Flavor::Qoder) {
        args.push("--strict-mcp-config".into());
        if matches!(flavor, Flavor::Claude) {
            args.extend(["--permission-prompt-tool".into(), "stdio".into()]);
        }
        // A steered/replayed message is echoed with `isReplay` and the uuid we gave it.
        args.push("--replay-user-messages".into());
    }
    if let Some(config) = crate::mcp_config::config_arg(flavor, &launch.env, &launch.mcp_servers) {
        args.push("--mcp-config".into());
        args.push(config);
    }
    if launch.bypass {
        args.push("--dangerously-skip-permissions".into());
    }
    if let Some(model) = &launch.model {
        args.push("--model".into());
        args.push(model.clone());
    }
    if let Some(effort) = &launch.effort {
        args.push(match flavor {
            Flavor::Qoder => "--reasoning-effort".into(),
            Flavor::Claude | Flavor::Codebuddy => "--effort".into(),
        });
        args.push(effort.clone());
    }
    if let Some(mode) = &launch.permission_mode {
        args.push("--permission-mode".into());
        args.push(match flavor {
            Flavor::Qoder => qoder_permission_mode(mode),
            Flavor::Claude | Flavor::Codebuddy => mode.clone(),
        });
    }
    if let Some(instructions) = &launch.instructions {
        args.push("--append-system-prompt".into());
        args.push(instructions.clone());
    }
    match start {
        Start::New(id) => args.extend(["--session-id".into(), id.clone()]),
        Start::Resume(id) => args.extend(["--resume".into(), id.clone()]),
        Start::Fork { from, id, at } => {
            args.extend([
                "--resume".into(),
                from.clone(),
                "--fork-session".into(),
                "--session-id".into(),
                id.clone(),
            ]);
            if let Some(at) = at {
                args.extend(["--resume-session-at".into(), at.clone()]);
            }
        }
    }
    args
}

/// Qoder CLI accepts snake_case choices on `--permission-mode`
/// (`default`, `accept_edits`, `bypass_permissions`, `dont_ask`, `auto`). Normalize camelCase
/// values configured in Claude Code's spelling so existing agent configs keep working.
fn qoder_permission_mode(mode: &str) -> String {
    match mode {
        "acceptEdits" => "accept_edits".into(),
        "bypassPermissions" => "bypass_permissions".into(),
        "dontAsk" => "dont_ask".into(),
        other => other.to_owned(),
    }
}

/// A user message; `uuid` names it for rewinding and forking.
/// A user message; `content` is the text, or an array of content blocks.
pub(crate) fn user_message(session_id: &str, uuid: &str, content: Value) -> Value {
    json!({
        "type": "user",
        "uuid": uuid,
        "session_id": session_id,
        "parent_tool_use_id": null,
        "message": { "role": "user", "content": content },
    })
}

/// A message with its files as Anthropic content blocks: images
/// and PDFs as base64 blocks, small text files as text, the rest by path. Just the text when
/// there are no files.
pub(crate) async fn user_content(prompt: &crossagents_core::Prompt) -> Value {
    use base64::Engine as _;
    if prompt.attachments.is_empty() {
        return Value::String(prompt.text.clone());
    }
    let mut blocks = vec![json!({ "type": "text", "text": prompt.text })];
    for a in &prompt.attachments {
        let native_image = matches!(
            a.mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        );
        let bytes = if native_image || a.is_pdf() {
            tokio::fs::read(&a.path).await.ok()
        } else {
            None
        };
        let block = match bytes {
            Some(bytes) => {
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                let kind = if native_image { "image" } else { "document" };
                json!({ "type": kind, "source": { "type": "base64", "media_type": a.mime, "data": data } })
            }
            None => match a.inline_text() {
                Some(text) => json!({ "type": "text", "text": a.as_file_block(&text) }),
                None => json!({ "type": "text", "text": a.reference() }),
            },
        };
        blocks.push(block);
    }
    Value::Array(blocks)
}

/// The control request that changes a running session's reasoning effort: Claude Code's
/// `apply_flag_settings`, Qoder's `apply_flag_settings` under `model.reasoningEffort`, and
/// CodeBuddy's `set_config` (for this session only, its settings file is left alone).
pub(crate) fn set_effort(flavor: Flavor, effort: &str) -> Value {
    match flavor {
        Flavor::Claude => {
            json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } })
        }
        Flavor::Codebuddy => {
            json!({ "subtype": "set_config", "config": { "reasoningEffort": effort } })
        }
        Flavor::Qoder => {
            json!({ "subtype": "apply_flag_settings", "settings": { "model": { "reasoningEffort": effort } } })
        }
    }
}

/// Qoder CLI's token usage spans both its OpenAI-style gateway (where `input_tokens`
/// already includes `cache_read_input_tokens`) and Anthropic-compatible BYOK (where
/// `input_tokens` excludes cache read and cache creation). When the cache fields exceed
/// `input_tokens`, they cannot be a subset and are added on top; otherwise `input_tokens`
/// is already the whole prompt.
pub fn qoder_input_tokens(usage: &Value) -> (u64, u64, u64) {
    let num = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let raw = num("input_tokens");
    let cache_read = num("cache_read_input_tokens");
    let cache_write = num("cache_creation_input_tokens");
    if cache_read + cache_write > raw {
        (raw + cache_read + cache_write, cache_read, cache_write)
    } else {
        (raw, cache_read, cache_write)
    }
}

pub(crate) fn control_request(id: &str, request: Value) -> Value {
    json!({ "type": "control_request", "request_id": id, "request": request })
}

pub(crate) fn control_success(id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": id, "response": response },
    })
}

pub(crate) fn control_error(id: &str, error: &str) -> Value {
    json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": id, "error": error },
    })
}

/// A `control_response`: its request id and the answer, or the error text.
pub(crate) fn control_answer(message: &Value) -> Option<(String, Result<Value, String>)> {
    let response = message.get("response")?;
    let id = response.get("request_id")?.as_str()?.to_owned();
    let answer = match response.get("subtype").and_then(Value::as_str) {
        Some("success") => Ok(response.get("response").cloned().unwrap_or(Value::Null)),
        _ => Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("control request failed")
            .to_owned()),
    };
    Some((id, answer))
}
