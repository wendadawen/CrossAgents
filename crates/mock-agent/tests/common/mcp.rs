//! An actual MCP stdio connection to the CrossAgents CLI, authenticated to a real Hub.
use super::{crossagents_bin, wait_limit};
use crossagents_core::tool_lifecycle::{McpRequestId, ToolOutcome};
use crossagents_core::{AgentId, EventKind};
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub struct McpStdio {
    pub child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl McpStdio {
    pub async fn start(base: &str, token: &str) -> Self {
        let mut child = Command::new(crossagents_bin())
            .arg("mcp")
            .env(crossagents_hub::collab::URL_ENV, base)
            .env(crossagents_hub::collab::TOKEN_ENV, token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut session = Self {
            child,
            input,
            output,
        };
        let initialized = session.request(1, "initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}})).await;
        assert_eq!(initialized["serverInfo"]["name"], "crossagents");
        session
            .write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        session
    }

    pub async fn write(&mut self, value: Value) {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
        self.input.flush().await.unwrap();
    }

    pub async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        let mut line = String::new();
        let n = tokio::time::timeout(wait_limit(), self.output.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0);
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id);
        assert!(response.get("error").is_none(), "{response}");
        response["result"].clone()
    }
}

pub fn metadata(value: &Value) -> (McpRequestId, ToolOutcome) {
    let meta = &value["_meta"]["crossagents.dev/evidence"];
    (
        serde_json::from_value(meta["request_id"].clone()).unwrap(),
        serde_json::from_value(meta["outcome"].clone()).unwrap(),
    )
}

pub async fn receipt_events(
    hub: &crossagents_hub::RunningHub,
    agent: AgentId,
    request_id: McpRequestId,
) -> Vec<EventKind> {
    hub.bus
        .store()
        .agent_events(agent, 0, 1000)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|event| {
            let matched = match &event.kind {
                EventKind::AgentMcpRequest { key, .. }
                | EventKind::AgentMcpCallerDisconnected { key } => key.request_id == request_id,
                EventKind::AgentMcpExecution { key, .. } => key.request.request_id == request_id,
                _ => false,
            };
            matched.then_some(event.kind)
        })
        .collect()
}

/// The physical agent's persisted credential, read from the real Hub home.
pub fn persisted_token(t: &super::TestHub, agent: AgentId) -> String {
    let tokens: Value =
        serde_json::from_slice(&std::fs::read(t.paths.home.join("agent-tokens.json")).unwrap())
            .unwrap();
    tokens
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, identity)| identity["agent"] == json!(agent))
        .map(|(token, _)| token.clone())
        .expect("physical session credential")
}

pub async fn tools(t: &super::TestHub, token: &str) -> reqwest::Response {
    t.client
        .get(format!("{}/v1/me/tools", t.base))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}
