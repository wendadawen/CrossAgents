//! `crossagents mcp`: the stdio MCP server mounted into solo and team sessions. It is a thin
//! proxy; tool definitions and logic live in the hub (`/v1/me/tools`).

use std::sync::Arc;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use crossagents_api_types::{ApiError, ListToolsResponse};
use crossagents_drivers::jsonrpc::{RpcError, RpcHandler, RpcPeer};
use serde_json::{Value, json};

use crossagents_hub::collab::{TOKEN_ENV, URL_ENV};

const PROTOCOL_VERSION: &str = "2025-06-18";

struct McpProxy {
    http: reqwest::Client,
    url: Option<String>,
    token: Option<String>,
}

impl McpProxy {
    /// Both values, or nothing. A global agy registration starts this process in
    /// every agy, including one that is not a CrossAgents session.
    /// Those processes still complete the handshake and expose no tools, so
    /// they do not sit on the hub or on login.
    fn endpoint(&self) -> Option<(&str, &str)> {
        match (self.url.as_deref(), self.token.as_deref()) {
            (Some(url), Some(token)) if !url.is_empty() && !token.is_empty() => Some((url, token)),
            _ => None,
        }
    }

    async fn list_tools(&self) -> Result<Value, RpcError> {
        let Some((url, token)) = self.endpoint() else {
            return Ok(json!({ "tools": [] }));
        };
        let resp = self
            .http
            .get(format!("{url}/v1/me/tools"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(internal)?;
        if !resp.status().is_success() {
            return Err(RpcError::new(
                -32000,
                format!("hub returned {}", resp.status()),
            ));
        }
        let list: ListToolsResponse = resp.json().await.map_err(internal)?;
        let tools: Vec<Value> = list
            .tools
            .into_iter()
            .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema }))
            .collect();
        Ok(json!({ "tools": tools }))
    }

    async fn call_tool(&self, params: Value) -> Result<Value, RpcError> {
        let name = params["name"]
            .as_str()
            .ok_or_else(|| RpcError::invalid_params("missing tool name"))?;
        let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
        let Some((url, token)) = self.endpoint() else {
            return Ok(json!({
                "content": [{
                    "type": "text",
                    "text": "This process has no CrossAgents session credentials, so Hub tools are not available."
                }],
                "isError": true
            }));
        };
        let resp = self
            .http
            .post(format!("{url}/v1/me/tools/{name}"))
            .bearer_auth(token)
            .json(&arguments)
            .send()
            .await;
        // Tool failures are reported to the model as results, not protocol errors.
        let (text, is_error) = match resp {
            Err(err) => (format!("cannot reach the CrossAgents hub: {err}"), true),
            Ok(resp) if resp.status().is_success() => {
                let value: Value = resp.json().await.unwrap_or(Value::Null);
                return Ok(json!({ "content": tool_content(value), "isError": false }));
            }
            Ok(resp) => {
                let status = resp.status();
                match resp.json::<ApiError>().await {
                    Ok(err) => (err.error.message, true),
                    Err(_) => (format!("hub returned {status}"), true),
                }
            }
        };
        Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
    }
}

/// A tool's result as MCP content: the JSON as text, and its `images` (`{ mime, data }`,
/// base64) as image blocks the model sees.
fn tool_content(mut value: Value) -> Vec<Value> {
    let images = value
        .as_object_mut()
        .and_then(|o| o.remove("images"))
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let mut content = vec![
        json!({ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }),
    ];
    content.extend(images.iter().filter_map(|image| {
        Some(json!({ "type": "image", "mimeType": image["mime"].as_str()?, "data": image["data"].as_str()? }))
    }));
    content
}

fn internal(err: impl std::fmt::Display) -> RpcError {
    RpcError::new(-32603, err.to_string())
}

#[async_trait]
impl RpcHandler for McpProxy {
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "crossagents", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "CrossAgents Hub tools. Use only the tools listed for your session. Browser tools drive a desktop window's built-in browser or connected Chrome tabs via `browser_*` and require that desktop window to be connected to this Hub. Solo sessions have browser tools only."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => self.list_tools().await,
            "tools/call" => self.call_tool(params).await,
            _ => Err(RpcError::method_not_found(method)),
        }
    }

    async fn notification(&self, _method: &str, _params: Value) {}
}

fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .context("failed to build MCP HTTP client")
}

pub async fn run() -> Result<()> {
    // Missing credentials are a process that is not one of our sessions (the
    // global agy entry, or a login that has not been given a token). The
    // handshake still completes; see [`McpProxy::endpoint`].
    let url = std::env::var(URL_ENV)
        .ok()
        .filter(|value| !value.is_empty());
    let token = std::env::var(TOKEN_ENV)
        .ok()
        .filter(|value| !value.is_empty());
    let http = build_http_client()?;
    let proxy = Arc::new(McpProxy { http, url, token });
    let (_peer, reader) = RpcPeer::spawn(tokio::io::stdin(), tokio::io::stdout(), proxy);
    let _ = reader.await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::{ChildStdin, ChildStdout, Command};

    use super::*;

    #[test]
    fn http_client_builds_with_no_proxy() {
        assert!(build_http_client().is_ok());
    }

    #[test]
    fn images_in_a_result_become_image_blocks() {
        let content = tool_content(json!({
            "path": "shot.png",
            "images": [{ "mime": "image/png", "data": "aW1n" }],
        }));
        assert_eq!(content.len(), 2);
        assert!(!content[0]["text"].as_str().unwrap().contains("aW1n"));
        assert_eq!(
            content[1],
            json!({ "type": "image", "mimeType": "image/png", "data": "aW1n" })
        );
        assert_eq!(tool_content(json!({ "ok": true })).len(), 1);
    }

    // The test executable doubles as a real stdio MCP child. Its environment
    // is independent of the parent and of the other concurrent children.
    #[tokio::test]
    #[ignore = "invoked in an isolated subprocess by the MCP tests"]
    async fn mcp_stdio_child() {
        run().await.unwrap();
    }

    async fn write_mcp(stdin: &mut ChildStdin, message: Value) {
        stdin
            .write_all(message.to_string().as_bytes())
            .await
            .unwrap();
        stdin.write_all(b"\n").await.unwrap();
        stdin.flush().await.unwrap();
    }

    async fn request_mcp(
        stdin: &mut ChildStdin,
        stdout: &mut BufReader<ChildStdout>,
        id: u64,
        method: &str,
        params: Value,
    ) -> Value {
        write_mcp(
            stdin,
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await;
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                stdout.read_line(&mut line).await.unwrap(),
                0,
                "MCP child closed before responding"
            );
            // The test harness also writes its own progress to stdout.
            if let Ok(response) = serde_json::from_str::<Value>(&line) {
                assert_eq!(response["id"], id);
                if let Some(error) = response.get("error") {
                    return json!({"error": error});
                }
                return response["result"].clone();
            }
        }
    }

    /// A complete MCP handshake over a subprocess's actual stdin and stdout.
    async fn handshake(
        endpoint: Option<(&str, &str)>,
        call: Option<Value>,
    ) -> (Value, Value, Option<Value>) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "cmd::mcp::tests::mcp_stdio_child",
                "--nocapture",
                "--quiet",
            ])
            .env_remove(URL_ENV)
            .env_remove(TOKEN_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some((url, token)) = endpoint {
            command.env(URL_ENV, url).env(TOKEN_ENV, token);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            let init = request_mcp(
                &mut stdin,
                &mut stdout,
                1,
                "initialize",
                json!({
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": {},
                        "clientInfo": { "name": "test", "version": "0" }
                }),
            )
            .await;
            write_mcp(
                &mut stdin,
                json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
            )
            .await;
            let tools = request_mcp(&mut stdin, &mut stdout, 2, "tools/list", json!({})).await;
            let called = match call {
                Some(params) => {
                    Some(request_mcp(&mut stdin, &mut stdout, 3, "tools/call", params).await)
                }
                None => None,
            };
            (init, tools, called)
        })
        .await;
        drop(stdin); // EOF must close the MCP process, including its test runtime.
        let exit = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        if exit.is_err() {
            child.kill().await.unwrap();
        }
        assert!(
            exit.expect("MCP process did not exit on EOF")
                .unwrap()
                .success()
        );
        result.expect("MCP handshake timed out")
    }

    fn tool_names(tools: &Value) -> Vec<&str> {
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect()
    }

    #[tokio::test]
    async fn a_process_without_credentials_handshakes_and_exposes_no_tools() {
        let (init, tools, called) =
            handshake(None, Some(json!({ "name": "whoami", "arguments": {} }))).await;
        assert_eq!(init["serverInfo"]["name"], "crossagents");
        assert_eq!(init["protocolVersion"], PROTOCOL_VERSION);
        assert!(tools["tools"].as_array().unwrap().is_empty(), "{tools}");
        let called = called.unwrap();
        assert_eq!(called["isError"], true);
        assert!(
            called["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no CrossAgents session credentials"),
            "{called}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_handshakes_use_each_sessions_hub_token() {
        use crossagents_core::{Agent, AgentId, AgentStatus};
        use crossagents_hub::{HubConfig, Paths};

        let home = tempfile::tempdir().unwrap();
        let hub = tokio::time::timeout(
            Duration::from_secs(20),
            crossagents_hub::start(HubConfig::new(Paths::new(home.path()), 0)),
        )
        .await
        .expect("hub start timed out")
        .expect("hub");
        let url = format!("http://{}", hub.addr);
        let store = hub.bus.store();
        let make = |name: &str, config: Value| Agent {
            id: AgentId::new(),
            name: name.into(),
            name_source: Default::default(),
            plugin: "antigravity".into(),
            driver: None,
            model: None,
            home: home.path().to_path_buf(),
            cwd: home.path().to_path_buf(),
            config,
            status: AgentStatus::Idle,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            topic: None,
            archived_at: None,
        };
        let conversation = make("Mina", json!({}));
        let teammate = make("Nico", json!({ "spawned_by_run": "run-1" }));
        store.insert_agent(&conversation).await.unwrap();
        store.insert_team_agent(&teammate).await.unwrap();
        store.insert_work(&crossagents_core::Work {
            id: crossagents_core::WorkId::new(), title: "Team".into(), repo: teammate.cwd.clone(),
            lead: teammate.id, team: vec![], team_permission: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(), archived_at: None,
        }).await.unwrap();
        let conversation_token = hub.issue_agent_token(conversation.id).await;
        let teammate_token = hub.issue_agent_token(teammate.id).await;
        assert_ne!(conversation_token, teammate_token);

        let (conversation_turn, teammate_turn, denied, quiet) =
            tokio::time::timeout(Duration::from_secs(30), async {
                tokio::join!(
                    handshake(
                        Some((&url, &conversation_token)),
                        Some(json!({ "name": "whoami", "arguments": {} })),
                    ),
                    handshake(
                        Some((&url, &teammate_token)),
                        Some(json!({ "name": "whoami", "arguments": {} })),
                    ),
                    handshake(
                        Some((&url, &teammate_token)),
                        Some(json!({ "name": "agent_spawn", "arguments": {} })),
                    ),
                    handshake(None, None),
                )
            })
            .await
            .expect("handshake timed out");

        let (init, tools, who) = conversation_turn;
        assert_eq!(init["serverInfo"]["name"], "crossagents");
        let names = tool_names(&tools);
        assert_eq!(names.len(), 13, "{tools}");
        assert!(names.iter().all(|name| name.starts_with("browser_")), "{tools}");
        let who = who.unwrap();
        assert_eq!(who["isError"], true);
        assert!(who["content"][0]["text"].as_str().unwrap().contains("not available"));

        let (_, teammate_tools, teammate_who) = teammate_turn;
        assert!(tool_names(&teammate_tools).contains(&"whoami"));
        assert!(
            !tool_names(&teammate_tools).contains(&"agent_spawn"),
            "{teammate_tools}"
        );
        assert!(
            !tool_names(&teammate_tools).contains(&"work_start"),
            "{teammate_tools}"
        );
        let teammate_who: Value = serde_json::from_str(
            teammate_who.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(teammate_who["name"], "Nico");

        let denied = denied.2.unwrap();
        assert_eq!(denied["isError"], true, "{denied}");
        assert!(
            denied["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not available"),
            "{denied}"
        );

        assert!(quiet.1["tools"].as_array().unwrap().is_empty(), "{quiet:?}");

        hub.shutdown();
        tokio::time::timeout(Duration::from_secs(5), hub.wait())
            .await
            .expect("hub shutdown timed out")
            .expect("hub shutdown failed");
    }
}
