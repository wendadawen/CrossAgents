use std::path::Path;

use crossagents_core::McpServerSpec;
use serde_json::{Map, Value, json};

/// MCP servers CrossAgents mounts are trusted: under `approvalPolicy = "never"` Codex
/// rejects every MCP tool call unless the server says so.
const MCP_APPROVAL_MODE: &str = "approve";

pub(crate) fn initialize_params() -> Value {
    json!({
        // Becomes the rollout's `originator`, used to attribute usage.
        "clientInfo": { "name": "crossagents", "title": "CrossAgents", "version": env!("CARGO_PKG_VERSION") },
        "capabilities": { "experimentalApi": false, "requestAttestation": false },
    })
}

/// Settings a thread needs on every start, resume and fork: Codex does not carry them
/// over (a fork falls back to config.toml defaults).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThreadSettings {
    pub model: Option<String>,
    pub cwd: String,
    /// `never`, `on-request`, `untrusted`.
    pub approval_policy: String,
    /// `read-only`, `workspace-write`, `danger-full-access`.
    pub sandbox: String,
    pub mcp_servers: Vec<McpServerSpec>,
    /// The speed tier (`priority`, `ultrafast`) from the agent's `config.speed`; `None` is
    /// the standard speed and sends nothing.
    pub service_tier: Option<String>,
}

impl ThreadSettings {
    fn params(&self) -> Map<String, Value> {
        let mut params = Map::new();
        if let Some(model) = &self.model {
            params.insert("model".into(), model.clone().into());
        }
        if let Some(tier) = &self.service_tier {
            params.insert("serviceTier".into(), tier.clone().into());
        }
        params.insert("cwd".into(), self.cwd.clone().into());
        params.insert("approvalPolicy".into(), self.approval_policy.clone().into());
        params.insert("sandbox".into(), self.sandbox.clone().into());
        // The person's ChatGPT apps (Linear, GitHub, …) stay out of hub agents: their tool
        // list is tens of thousands of tokens and buries the hub's own tools.
        let mut config = json!({ "features": { "apps": false } });
        if !self.mcp_servers.is_empty() {
            config["mcp_servers"] = mcp_config(&self.mcp_servers);
        }
        params.insert("config".into(), config);
        params
    }
}

/// `config.mcp_servers` for a thread: the same shape as `[mcp_servers.<name>]` in
/// config.toml.
pub(crate) fn mcp_config(servers: &[McpServerSpec]) -> Value {
    let map: Map<String, Value> = servers
        .iter()
        .map(|s| {
            (
                s.name.clone(),
                json!({
                    "command": path_str(&s.command),
                    "args": s.args,
                    "env": s.env,
                    "default_tools_approval_mode": MCP_APPROVAL_MODE,
                }),
            )
        })
        .collect();
    Value::Object(map)
}

fn path_str(path: &Path) -> String {
    path.display().to_string()
}

pub(crate) fn thread_start(settings: &ThreadSettings, instructions: Option<&str>) -> Value {
    let mut params = settings.params();
    if let Some(text) = instructions {
        params.insert("developerInstructions".into(), text.into());
    }
    Value::Object(params)
}

pub(crate) fn thread_resume(thread_id: &str, settings: &ThreadSettings) -> Value {
    let mut params = settings.params();
    params.insert("threadId".into(), thread_id.into());
    params.insert("excludeTurns".into(), true.into());
    Value::Object(params)
}

pub(crate) fn thread_fork(
    thread_id: &str,
    last_turn_id: Option<&str>,
    settings: &ThreadSettings,
    instructions: Option<&str>,
) -> Value {
    let mut params = settings.params();
    params.insert("threadId".into(), thread_id.into());
    if let Some(turn) = last_turn_id {
        params.insert("lastTurnId".into(), turn.into());
    }
    if let Some(text) = instructions {
        params.insert("developerInstructions".into(), text.into());
    }
    params.insert("excludeTurns".into(), true.into());
    Value::Object(params)
}

pub(crate) fn turn_start(
    thread_id: &str,
    prompt: &crossagents_core::Prompt,
    model: Option<&str>,
    effort: Option<&str>,
    service_tier: Option<Option<&str>>,
) -> Value {
    let mut params = Map::new();
    params.insert("threadId".into(), thread_id.into());
    params.insert("input".into(), user_input(prompt));
    if let Some(model) = model {
        params.insert("model".into(), model.into());
    }
    if let Some(effort) = effort {
        params.insert("effort".into(), effort.into());
    }
    // Codex keeps the tier for the thread's later turns. Nothing is sent for a thread that
    // never had one; `Some(None)` (a tier that was picked, then dropped) is JSON null, which
    // takes the thread back to the standard speed.
    match service_tier {
        Some(Some(tier)) => {
            params.insert("serviceTier".into(), tier.into());
        }
        Some(None) => {
            params.insert("serviceTier".into(), Value::Null);
        }
        None => {}
    }
    Value::Object(params)
}

/// `turn/steer`: more input for the running turn. `expectedTurnId` makes Codex refuse it
/// when the turn it was meant for has ended (the hub then queues the message).
pub(crate) fn turn_steer(
    thread_id: &str,
    prompt: &crossagents_core::Prompt,
    expected_turn_id: &str,
) -> Value {
    json!({
        "threadId": thread_id,
        "input": user_input(prompt),
        "expectedTurnId": expected_turn_id,
    })
}

/// `turn/start` input items: the text, images by path
/// (`localImage`, which Codex reads itself), small text files inline, the rest by path.
pub(crate) fn user_input(prompt: &crossagents_core::Prompt) -> Value {
    let text = |text: String| json!({ "type": "text", "text": text, "text_elements": [] });
    let mut items = vec![text(prompt.text.clone())];
    for a in &prompt.attachments {
        items.push(if a.is_image() {
            json!({ "type": "localImage", "path": a.path })
        } else {
            match a.inline_text() {
                Some(body) => text(a.as_file_block(&body)),
                None => text(a.reference()),
            }
        });
    }
    Value::Array(items)
}
