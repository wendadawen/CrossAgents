use std::collections::BTreeMap;

use crossagents_core::{
    CoreError, Driver, McpServerSpec, PermissionPolicy, SessionEventKind, StopReason,
};
use serde_json::{Value, json};

use super::super::{Cli, CursorNativeDriver};
use super::{mock_cli, server, spec};

#[tokio::test]
async fn acp_resume_requires_explicit_unrestricted_permission() {
    let driver = CursorNativeDriver::new("cursor", Cli::at(vec!["unused-cli".into()]), vec![]);
    let root = tempfile::tempdir().unwrap();
    for permission in [
        PermissionPolicy::Bypass,
        PermissionPolicy::Guard,
        PermissionPolicy::Deny,
    ] {
        let (mut spec, _rx) = spec(root.path());
        spec.permission = permission;
        if permission != PermissionPolicy::Bypass {
            spec.agent.config = json!({"permission":"bypass"});
        }
        let result = driver.resume("cursor-acp:existing-chat", spec).await;
        assert!(matches!(result, Err(CoreError::Agent(message)) if message.contains("explicit")));
    }
}

#[tokio::test]
async fn default_permission_with_mcp_keeps_the_headless_protocol() {
    let root = tempfile::tempdir().unwrap();
    let command = mock_cli(
        root.path(),
        "if ($args[0] -eq 'create-chat') { Write-Output 'headless-chat' } else { exit 1 }",
        "[ \"$1\" = create-chat ] || exit 1; printf 'headless-chat\\n'",
    );
    let driver = CursorNativeDriver::new("cursor", Cli::at(command), vec![]);
    let (mut spec, mut rx) = spec(root.path());
    spec.mcp_servers = vec![server()];
    let session = driver.open(spec).await.unwrap();
    assert_eq!(session.session_id(), "headless-chat");
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Warning { message } if message.contains("explicit unrestricted permission setting"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn duplicate_session_mcp_names_fail_before_cli_launch() {
    let root = tempfile::tempdir().unwrap();
    let driver = CursorNativeDriver::new("cursor", Cli::at(vec!["unused-cli".into()]), vec![]);
    let (mut spec, _rx) = spec(root.path());
    spec.mcp_servers = vec![server(), server()];
    assert!(
        matches!(driver.open(spec).await, Err(CoreError::Agent(message)) if message.contains("duplicate Cursor session MCP server"))
    );
}

#[tokio::test]
async fn explicit_mcp_session_uses_acp_and_reloads_with_only_current_servers() {
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("rpc.jsonl");
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}"#;
    let created = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture-chat","configOptions":[{"id":"model","category":"model","type":"select","currentValue":"gpt-5","options":[{"value":"gpt-5","name":"GPT-5"},{"value":"next","name":"Next"}]}]}}"#;
    let configured = r#"{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","category":"model","type":"select","currentValue":"next","options":[{"value":"gpt-5","name":"GPT-5"},{"value":"next","name":"Next"}]}]}}"#;
    let replay = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-chat","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old history"}}}}"#;
    let approval = r#"{"jsonrpc":"2.0","id":42,"method":"session/request_permission","params":{"sessionId":"fixture-chat","toolCall":{"toolCallId":"tool-1","title":"probe: ping","kind":"other"},"options":[{"optionId":"allow-once","kind":"allow_once"},{"optionId":"allow-always","kind":"allow_always"},{"optionId":"reject-once","kind":"reject_once"}]}}"#;
    let result = r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#;
    let windows = format!(
        r#"
if ($args[0] -ne 'acp') {{ exit 1 }}
foreach ($r in @('{init}', '{created}', '{configured}', '{approval}', '{result}')) {{
  $line = [Console]::In.ReadLine()
  Add-Content -Path $env:ACP_TEST_LOG -Value $line
  if ($line.Contains('session/load')) {{ [Console]::Out.WriteLine('{replay}') }}
  [Console]::Out.WriteLine($r)
  [Console]::Out.Flush()
}}
"#
    );
    let unix = format!(
        r#"
[ "$1" = acp ] || exit 1
for r in '{init}' '{created}' '{configured}' '{approval}' '{result}'; do
  IFS= read -r line || exit 2
  printf '%s\n' "$line" >> "$ACP_TEST_LOG"
  case "$line" in *'session/load'*) printf '%s\n' '{replay}';; esac
  printf '%s\n' "$r"
done
"#
    );
    let driver = CursorNativeDriver::new(
        "cursor",
        Cli::at(mock_cli(root.path(), &windows, &unix)),
        vec![],
    );
    let make_spec = |name: &str, value: &str| {
        let (mut spec, rx) = spec(root.path());
        spec.agent.config = json!({"permission":"bypass"});
        spec.mcp_servers = vec![McpServerSpec {
            name: name.into(),
            env: BTreeMap::from([("TOKEN".into(), value.into())]),
            ..server()
        }];
        spec.env
            .push(("ACP_TEST_LOG".into(), log.display().to_string()));
        (spec, rx)
    };
    let (mut first, mut rx) = make_spec("first-server", "first-token");
    first.agent.model = Some("next".into());
    let session = driver.open(first).await.unwrap();
    let id = session.session_id().to_owned();
    assert_eq!(id, "cursor-acp:fixture-chat");
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::ToolScopeStarted { session_id, turn_scoped: false } if session_id == "fixture-chat")
    );
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Started { session_id } if session_id == id)
    );
    assert_eq!(
        session.prompt("first").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    session.suspend().await.unwrap();

    let (second, mut rx) = make_spec("second-server", "rotated-token");
    let session = driver.resume(&id, second).await.unwrap();
    assert_eq!(session.session_id(), id);
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::ToolScopeStarted { session_id, turn_scoped: false } if session_id == "fixture-chat")
    );
    assert!(
        matches!(rx.try_recv().unwrap().kind, SessionEventKind::Started { session_id } if session_id == id)
    );
    session.set_model(Some("next"), None).await.unwrap();
    assert_eq!(
        session.prompt("second").await.unwrap().stop_reason,
        StopReason::EndTurn
    );
    session.shutdown().await;

    let messages: Vec<Value> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).unwrap())
        .collect();
    let new = messages
        .iter()
        .find(|m| m["method"] == "session/new")
        .unwrap();
    let load = messages
        .iter()
        .find(|m| m["method"] == "session/load")
        .unwrap();
    assert_eq!(new["params"]["mcpServers"][0]["name"], "first-server");
    assert_eq!(
        new["params"]["mcpServers"][0]["env"][0]["value"],
        "first-token"
    );
    assert_eq!(load["params"]["sessionId"], "fixture-chat");
    assert_eq!(load["params"]["mcpServers"][0]["name"], "second-server");
    assert_eq!(
        load["params"]["mcpServers"][0]["env"][0]["value"],
        "rotated-token"
    );
    assert_eq!(load["params"]["mcpServers"].as_array().unwrap().len(), 1);
    let model_changes: Vec<_> = messages
        .iter()
        .filter(|m| m["method"] == "session/set_config_option" && m["params"]["value"] == "next")
        .collect();
    assert_eq!(model_changes.len(), 2);
    let prompts: Vec<_> = messages
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    for message in model_changes.into_iter().chain(prompts) {
        assert_eq!(message["params"]["sessionId"], "fixture-chat");
    }
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["id"] == 42 && m["result"]["outcome"]["optionId"] == "allow-once")
            .count(),
        2
    );
}
