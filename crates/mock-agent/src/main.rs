//! A scriptable ACP agent for tests. Each prompt is answered with `echo(model=<m>): <text>`
//! after acting on any of these markers:
//!
//! - `[tool]`  request permission to edit CI configuration, then echo the chosen option
//! - `[tool-read]` / `[tool-execute]` / `[tool-unknown]` request permission for a read,
//!   an opaque command or an ID-only request respectively; no fixture performs the action
//! - `[slow]`  keep the turn running until cancelled
//! - `[crash]` exit the process immediately
//! - `[fail]`  fail the turn with an error, as a model the account cannot run does;
//!   `[fail#MODEL]` only when the session's model is MODEL
//! - `[write ...]` / `[call ...]` directives, see [`script`]. A prompt without directives
//!   that carries a `task_id:` line repeats the session's last directives (for retries).
//!
//! `crossagents-mock-agent app-server` speaks the `codex app-server` protocol instead, see
//! [`app_server`]; `crossagents-mock-agent stream-json` Claude Code's (and CodeBuddy's)
//! stream-json protocol, see [`stream_json`].

mod app_server;
mod script;
mod scripted;
mod stream_json;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_drivers::jsonrpc::{RpcError, RpcHandler, RpcPeer};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

use crate::scripted::{McpLaunch, Scripted};

struct MockAgent {
    peer: Mutex<Option<RpcPeer>>,
    peer_ready: Notify,
    model: Mutex<String>,
    mode: Mutex<String>,
    cancelled: Notify,
    script: Scripted,
    turns: Mutex<u32>,
    /// What `initialize` declares in `promptCapabilities`; `--no-images` clears it.
    images: bool,
}

impl MockAgent {
    async fn peer(&self) -> RpcPeer {
        // `main` stores the peer right after spawning it; wait out that tiny window.
        loop {
            let notified = self.peer_ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(peer) = self.peer.lock().await.clone() {
                return peer;
            }
            notified.await;
        }
    }

    async fn update(&self, session_id: &str, update: Value) {
        let _ = self.peer().await.notify(
            "session/update",
            json!({ "sessionId": session_id, "update": update }),
        );
    }

    async fn say(&self, session_id: &str, text: &str) {
        self.update(
            session_id,
            json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }),
        )
        .await;
    }

    async fn prompt(&self, params: Value) -> Result<Value, RpcError> {
        let session_id = params["sessionId"].as_str().unwrap_or_default().to_owned();
        let blocks = params["prompt"].as_array().cloned().unwrap_or_default();
        // Instructions go ahead of the first message; they are not part of it. The
        // message is the last text block that is not a file the driver inlined; file
        // blocks are echoed after it.
        let is_file =
            |text: &str| text.starts_with("<file name=\"") || text.starts_with("[attached file: ");
        let text: String = blocks
            .iter()
            .rev()
            .filter_map(|b| b["text"].as_str())
            .find(|text| !is_file(text))
            .unwrap_or_default()
            .to_owned();
        let files: Vec<&str> = blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .filter(|text| is_file(text))
            .collect();
        // Images travel as image blocks when the agent declared them.
        let images: Vec<String> = blocks
            .iter()
            .filter(|b| b["type"] == "image")
            .map(|b| {
                let mime = b["mimeType"].as_str().unwrap_or("image/*");
                let bytes = b["data"]
                    .as_str()
                    .and_then(|data| STANDARD.decode(data).ok())
                    .map_or(0, |bytes| bytes.len());
                format!("[image {mime} {bytes} bytes]")
            })
            .collect();
        let card = blocks.len() > 1
            && blocks[0]["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("You are ") && t.contains("[note instructions]"));

        if text.contains("[crash]") {
            std::process::exit(3);
        }
        let model = self.model.lock().await.clone();
        if text.contains("[fail]") || text.contains(&format!("[fail#{model}]")) {
            return Err(RpcError::new(
                crossagents_drivers::jsonrpc::INTERNAL_ERROR,
                "There's an issue with the selected model (mock-gone)",
            ));
        }
        if text.contains("[slow]") {
            self.say(&session_id, "working").await;
            tokio::select! {
                _ = self.cancelled.notified() => return Ok(json!({ "stopReason": "cancelled" })),
                _ = tokio::time::sleep(Duration::from_secs(600)) => {}
            }
        }
        let tool = if text.contains("[tool]") {
            Some(json!({
                "kind": "edit", "title": "Edit .github/workflows/ci.yml",
                "rawInput": { "path": ".github/workflows/ci.yml" }
            }))
        } else if text.contains("[tool-read]") {
            Some(json!({
                "kind": "read", "title": "Read src/main.rs",
                "rawInput": { "path": "src/main.rs" }
            }))
        } else if text.contains("[tool-execute]") {
            Some(json!({
                "kind": "execute", "title": "git status",
                "rawInput": { "command": "git status" }
            }))
        } else if text.contains("[tool-unknown]") {
            Some(json!({ "kind": "execute", "title": "Run mock tool" }))
        } else {
            None
        };
        if let Some(mut tool_call) = tool {
            let tool_id = format!("t{}", *self.turns.lock().await + 1);
            tool_call["toolCallId"] = json!(tool_id);
            tool_call["status"] = json!("pending");
            let mut update = tool_call.clone();
            update["sessionUpdate"] = json!("tool_call");
            self.update(&session_id, update).await;
            // Exercise an ID-only permission request explicitly, independent of the
            // earlier tool notification. Typed requests carry their own kind and title.
            if text.contains("[tool-unknown]") {
                tool_call = json!({ "toolCallId": tool_id });
            }
            let answer: Value = self
                .peer()
                .await
                .request(
                    "session/request_permission",
                    json!({
                        "sessionId": session_id,
                        "toolCall": tool_call,
                        "options": [
                            { "optionId": "yes", "name": "Allow", "kind": "allow_once" },
                            { "optionId": "no", "name": "Reject", "kind": "reject_once" }
                        ]
                    }),
                )
                .await?;
            let chosen = answer["outcome"]["optionId"]
                .as_str()
                .unwrap_or("cancelled");
            let status = if chosen == "yes" { "completed" } else { "failed" };
            self.update(
                &session_id,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": tool_id, "status": status
                }),
            )
            .await;
            self.say(&session_id, &format!("permission={chosen} "))
                .await;
        }

        // `[running]` starts a command and never says it ended, like a build left going in
        // the background while the agent carries on.
        if text.contains("[running]") {
            self.update(
                &session_id,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "bg1",
                    "title": "cargo test --workspace", "kind": "execute", "status": "in_progress"
                }),
            )
            .await;
        }

        // `[env NAME]` reports an environment variable (tests check account binding).
        if let Some(rest) = text.split("[env ").nth(1)
            && let Some(name) = rest.split(']').next()
        {
            let value = std::env::var(name).unwrap_or_default();
            self.say(&session_id, &format!("env {name}={value}\n"))
                .await;
        }
        let all_text: Vec<&str> = blocks.iter().filter_map(|b| b["text"].as_str()).collect();
        let model = self.model.lock().await.clone();
        for line in self.script.run(&all_text.join("\n"), &model).await {
            self.say(&session_id, &format!("{line}\n")).await;
        }

        let model = self.model.lock().await.clone();
        let mode = self.mode.lock().await.clone();
        // Every session gets who it is and its role's guide; only instructions that ask for it
        // (see `card`) are noted, so a test can see them arrive.
        if card {
            self.say(&session_id, "[instructions received] ").await;
        }
        self.say(&session_id, &format!("echo(model={model},mode={mode}): "))
            .await;
        self.say(&session_id, &text).await;
        for file in &files {
            self.say(&session_id, &format!("\n{file}")).await;
        }
        for image in &images {
            self.say(&session_id, &format!("\n{image}")).await;
        }
        // Cumulative session cost, as ACP agents report it: opus costs 10x haiku per turn.
        let turns = {
            let mut turns = self.turns.lock().await;
            *turns += 1;
            *turns
        };
        let rate = if model.contains("haiku") { 0.001 } else { 0.01 };
        self.update(
            &session_id,
            json!({
                "sessionUpdate": "usage_update", "used": 42, "size": 1000,
                "cost": { "amount": rate * f64::from(turns), "currency": "USD" }
            }),
        )
        .await;
        Ok(json!({ "stopReason": "end_turn" }))
    }
}

#[async_trait]
impl RpcHandler for MockAgent {
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": false,
                    "mcpCapabilities": { "http": false, "sse": false },
                    "promptCapabilities": { "image": self.images, "audio": false, "embeddedContext": false }
                },
                "agentInfo": { "name": "crossagents-mock-agent", "version": "0" }
            })),
            "session/new" => {
                *self.script.cwd.lock().await =
                    PathBuf::from(params["cwd"].as_str().unwrap_or("."));
                *self.script.server.lock().await = params["mcpServers"]
                    .as_array()
                    .and_then(|servers| {
                        servers
                            .iter()
                            .find(|server| server["name"] == "crossagents")
                            .or_else(|| servers.first())
                    })
                    .map(|server| McpLaunch {
                        command: server["command"].as_str().unwrap_or_default().to_owned(),
                        args: server["args"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|a| a.as_str().unwrap_or_default().to_owned())
                            .collect(),
                        env: server["env"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|v| {
                                (
                                    v["name"].as_str().unwrap_or_default().to_owned(),
                                    v["value"].as_str().unwrap_or_default().to_owned(),
                                )
                            })
                            .collect(),
                    });
                Ok(json!({
                "sessionId": "mock-session",
                "modes": {
                    "currentModeId": "default",
                    "availableModes": [ { "id": "default", "name": "Default" }, { "id": "bypassPermissions", "name": "Bypass" } ]
                },
                "configOptions": [{
                    "id": "model", "name": "Model", "category": "model", "type": "select",
                    "currentValue": "mock-opus",
                    "options": [ { "value": "mock-opus", "name": "Mock Opus" }, { "value": "mock-haiku", "name": "Mock Haiku" } ]
                }]
                }))
            }
            "session/set_mode" => {
                *self.mode.lock().await = params["modeId"].as_str().unwrap_or_default().into();
                Ok(json!({}))
            }
            "session/set_config_option" => {
                *self.model.lock().await = params["value"].as_str().unwrap_or_default().into();
                Ok(json!({ "configOptions": [] }))
            }
            "session/prompt" => self.prompt(params).await,
            _ => Err(RpcError::method_not_found(method)),
        }
    }

    async fn notification(&self, method: &str, _params: Value) {
        if method == "session/cancel" {
            self.cancelled.notify_waiters();
        }
    }
}

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("app-server") {
        app_server::run().await;
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("stream-json") {
        stream_json::run(std::env::args().skip(2).collect()).await;
        return;
    }
    let agent = Arc::new(MockAgent {
        peer: Mutex::new(None),
        peer_ready: Notify::new(),
        model: Mutex::new("mock-opus".into()),
        mode: Mutex::new("default".into()),
        cancelled: Notify::new(),
        script: Scripted::default(),
        turns: Mutex::default(),
        images: !std::env::args().any(|arg| arg == "--no-images"),
    });
    let (peer, reader) = RpcPeer::spawn(tokio::io::stdin(), tokio::io::stdout(), agent.clone());
    *agent.peer.lock().await = Some(peer);
    agent.peer_ready.notify_waiters();
    let _ = reader.await;
}
