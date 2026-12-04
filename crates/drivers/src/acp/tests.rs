use crossagents_core::driver::{DriverToolEvent, DriverToolObservation, DriverTurnRef};
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    DriverSession, OutputStream, PermissionDecision, PermissionHandler, PermissionRequest,
    SessionEventKind,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::events::{ClientHandler, choose_permission, parse_detail, parse_update};
use super::session::bypass_mode;
use super::wire::{
    PermissionOption, PermissionOutcome, ProtocolSessionId, SessionMode, is_effort_option, method,
};
use super::*;
use crate::jsonrpc::RpcHandler;

#[test]
fn bypass_prefers_allow_always_and_deny_rejects() {
    let options: Vec<PermissionOption> = serde_json::from_value(json!([
        { "optionId": "a1", "name": "Allow", "kind": "allow_once" },
        { "optionId": "a2", "name": "Always", "kind": "allow_always" },
        { "optionId": "r1", "name": "Reject", "kind": "reject_once" },
    ]))
    .unwrap();
    assert_eq!(
        choose_permission(PermissionPolicy::Bypass, &options),
        PermissionOutcome::Selected {
            option_id: "a2".into()
        }
    );
    assert_eq!(
        choose_permission(PermissionPolicy::Deny, &options),
        PermissionOutcome::Selected {
            option_id: "r1".into()
        }
    );
    assert_eq!(
        choose_permission(PermissionPolicy::Deny, &options[..2]),
        PermissionOutcome::Cancelled
    );
}

#[test]
fn finds_the_unrestricted_mode() {
    let modes = |ids: &[&str]| -> Vec<SessionMode> {
        ids.iter()
            .map(|id| SessionMode { id: (*id).into() })
            .collect()
    };
    let codex = modes(&["read-only", "workspace-write", "agent", "agent-full-access"]);
    assert_eq!(bypass_mode(&codex).unwrap().id, "agent-full-access");
    let claude = modes(&["default", "acceptEdits", "plan", "bypassPermissions"]);
    assert_eq!(bypass_mode(&claude).unwrap().id, "bypassPermissions");
    assert!(bypass_mode(&modes(&["default", "plan"])).is_none());
}

#[test]
fn parses_updates() {
    let chunk = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hi" } });
    assert_eq!(
        parse_update(&chunk),
        Some(SessionEventKind::Output {
            stream: OutputStream::Text,
            text: "hi".into()
        })
    );
    let tool = json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read x", "kind": "read", "status": "in_progress" });
    assert!(matches!(
        parse_update(&tool),
        Some(SessionEventKind::ToolObserved {
            observation: DriverToolObservation {
                event: DriverToolEvent::Started {
                    lifecycle: ToolLifecycle::Running,
                    ..
                },
                ..
            }
        })
    ));
    let usage = json!({ "sessionUpdate": "usage_update", "used": 10, "size": 100, "cost": { "amount": 0.5, "currency": "USD" } });
    assert_eq!(
        parse_update(&usage),
        Some(SessionEventKind::Usage {
            used: 10,
            size: 100,
            cost_usd: Some(0.5),
            tokens: None,
        })
    );
    assert_eq!(
        parse_update(&json!({ "sessionUpdate": "plan", "entries": [] })),
        None
    );
}

#[test]
fn tool_details_from_content_and_raw_io() {
    // As Claude Code's ACP adapter reports an edit and a shell command.
    let edit = json!({ "sessionUpdate": "tool_call_update", "toolCallId": "e1", "status": "completed",
        "content": [{ "type": "diff", "path": "/w/a.txt", "oldText": "one\ntwo\n", "newText": "one\nthree\n" }] });
    let Some(SessionEventKind::ToolObserved {
        observation:
            DriverToolObservation {
                event: DriverToolEvent::DetailSnapshot { detail },
                ..
            },
    }) = parse_detail(&edit)
    else {
        panic!("no detail")
    };
    assert_eq!(detail.changes[0].kind, "update");
    assert_eq!(
        detail.changes[0].diff,
        "@@ -1,2 +1,2 @@\n one\n-two\n+three\n"
    );
    let shell = json!({ "sessionUpdate": "tool_call", "toolCallId": "s1", "title": "ls", "kind": "execute",
        "rawInput": { "command": "ls -la" },
        "content": [{ "type": "content", "content": { "type": "text", "text": "a.txt" } }] });
    let Some(SessionEventKind::ToolObserved {
        observation:
            DriverToolObservation {
                event: DriverToolEvent::DetailSnapshot { detail },
                ..
            },
    }) = parse_detail(&shell)
    else {
        panic!("no detail")
    };
    assert_eq!(detail.command.as_deref(), Some("ls -la"));
    assert_eq!(detail.output.as_deref(), Some("a.txt"));
    assert!(parse_detail(&json!({ "sessionUpdate": "tool_call", "toolCallId": "x" })).is_none());
}

#[tokio::test]
async fn guard_rejects_without_handler_and_delegates_with_handler() {
    let options: Vec<PermissionOption> = serde_json::from_value(json!([
        { "optionId": "a1", "name": "Allow", "kind": "allow_once" },
        { "optionId": "a2", "name": "Always", "kind": "allow_always" },
        { "optionId": "r1", "name": "Reject", "kind": "reject_once" },
    ]))
    .unwrap();

    // Without a PermissionHandler, Guard must fail closed rather than auto-approving.
    assert_eq!(
        choose_permission(PermissionPolicy::Guard, &options),
        PermissionOutcome::Selected {
            option_id: "r1".into()
        }
    );

    struct FixedHandler(PermissionDecision);
    #[async_trait]
    impl PermissionHandler for FixedHandler {
        async fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
            assert_eq!(request.id, "42");
            assert_eq!(request.kind, "execute");
            assert_eq!(request.title, "Run echo");
            assert!(request.command.is_none());
            self.0
        }
    }

    let (events, mut rx) = mpsc::unbounded_channel();
    let handler = ClientHandler {
        events,
        permission: PermissionPolicy::Guard,
        permissions: Some(Arc::new(FixedHandler(PermissionDecision::Allow))),
        once_only: false,
        protocol_session_id: Default::default(),
        active_prompt: Default::default(),
    };
    let res = handler
        .request_with_id(
            &json!(42),
            method::SESSION_REQUEST_PERMISSION,
            json!({
                "sessionId": "s1",
                "toolCall": { "toolCallId": "tc-1", "kind": "execute", "title": "Run echo",
                    "rawInput": {"command": "/bin/cat .github/workflows/ci.yml"} },
                "options": options,
            }),
        )
        .await;
    let res = res.result.unwrap();
    assert_eq!(
        res,
        json!({ "outcome": { "outcome": "selected", "optionId": "a1" } })
    );
    let event = rx.try_recv().unwrap();
    assert!(matches!(
        event.kind,
        SessionEventKind::PermissionRequested {
            decision: PermissionDecision::Allow,
            ..
        }
    ));
}

#[tokio::test]
async fn ephemeral_authorizations_never_select_global_permissions() {
    let (events, mut rx) = mpsc::unbounded_channel();
    let handler = ClientHandler {
        events,
        permission: PermissionPolicy::Bypass,
        permissions: None,
        once_only: true,
        protocol_session_id: std::sync::OnceLock::from(ProtocolSessionId::new("fixture-chat")),
        active_prompt: Default::default(),
    };
    for wrong_id in ["other-chat", "cursor-acp:fixture-chat"] {
        let wrong_session = handler
            .request(
                method::SESSION_REQUEST_PERMISSION,
                json!({
                    "sessionId": wrong_id,
                    "toolCall": { "toolCallId": "fixture", "title": "Read-only fixture" },
                    "options": [{ "optionId": "allow", "kind": "allow_once" }]
                }),
            )
            .await
            .unwrap();
        assert_eq!(wrong_session, json!({"outcome":{"outcome":"cancelled"}}));
        handler
            .notification(
                method::SESSION_UPDATE,
                json!({
                    "sessionId": wrong_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "wrong session"}
                    }
                }),
            )
            .await;
        assert!(rx.try_recv().is_err());
    }
    let reply = handler
        .request(
            method::SESSION_REQUEST_PERMISSION,
            json!({
                "sessionId": "fixture-chat",
                "toolCall": { "toolCallId": "fixture", "title": "Read-only fixture" },
                "options": [{ "optionId": "global", "kind": "allow_always" }]
            }),
        )
        .await
        .unwrap();
    assert_eq!(reply, json!({"outcome":{"outcome":"cancelled"}}));
    assert!(matches!(
        rx.try_recv().unwrap().kind,
        SessionEventKind::PermissionRequested {
            decision: PermissionDecision::Allow,
            ..
        }
    ));

    struct Deny;
    #[async_trait]
    impl PermissionHandler for Deny {
        async fn decide(&self, _request: &PermissionRequest) -> PermissionDecision {
            PermissionDecision::Deny
        }
    }
    let (events, mut rx) = mpsc::unbounded_channel();
    let handler = ClientHandler {
        events,
        permissions: Some(Arc::new(Deny)),
        ..handler
    };
    let reply = handler
        .request(
            method::SESSION_REQUEST_PERMISSION,
            json!({
                "sessionId": "fixture-chat",
                "toolCall": { "toolCallId": "fixture", "title": "Read-only fixture" },
                "options": [
                    { "optionId": "allow", "kind": "allow_once" },
                    { "optionId": "reject", "kind": "reject_once" }
                ]
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        reply,
        json!({"outcome":{"outcome":"selected","optionId":"reject"}})
    );
    assert!(matches!(
        rx.try_recv().unwrap().kind,
        SessionEventKind::PermissionRequested {
            decision: PermissionDecision::Deny,
            ..
        }
    ));
}

fn scripted_acp_launch(dir: &Path, responses: &[&str]) -> AcpLaunch {
    let log = dir.join("acp.log");
    let (program, args) = if cfg!(windows) {
        let script = dir.join("acp.ps1");
        let responses = responses.join("', '");
        std::fs::write(
            &script,
            format!(
                "foreach ($r in @('{responses}')) {{\n\
                   $line = [Console]::In.ReadLine()\n\
                   Add-Content -Path $env:ACP_TEST_LOG -Value $line\n\
                   [Console]::Out.WriteLine($r)\n\
                   [Console]::Out.Flush()\n\
                 }}\n"
            ),
        )
        .unwrap();
        (
            "powershell".to_owned(),
            vec![
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                script.display().to_string(),
            ],
        )
    } else {
        let script = dir.join("acp.sh");
        let responses = responses.join("' '");
        std::fs::write(
            &script,
            format!(
                "for r in '{responses}'; do\n\
                   IFS= read -r line || exit 1\n\
                   printf '%s\\n' \"$line\" >> \"$ACP_TEST_LOG\"\n\
                   printf '%s\\n' \"$r\"\n\
                 done\n"
            ),
        )
        .unwrap();
        ("sh".to_owned(), vec![script.display().to_string()])
    };
    AcpLaunch {
        program,
        args,
        env: vec![("ACP_TEST_LOG".into(), log.display().to_string())],
        cwd: dir.to_path_buf(),
    }
}

#[tokio::test]
async fn shutdown_sends_session_close_when_supported_and_awaits_reader_task() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("acp.log");
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}"#;
    let new_session = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-close"}}"#;
    let close_ok = r#"{"jsonrpc":"2.0","id":3,"result":{}}"#;
    let (events, mut rx) = mpsc::unbounded_channel();
    let session = AcpSession::start(AcpOptions {
        launch: scripted_acp_launch(dir.path(), &[init, new_session, close_ok]),
        mcp_servers: vec![],
        permission: PermissionPolicy::Deny,
        model: None,
        instructions: None,
        events,
    })
    .await
    .unwrap();

    assert_eq!(session.session_id(), "s-close");
    assert!(matches!(
        rx.try_recv().unwrap().kind,
        SessionEventKind::Started { session_id } if session_id == "s-close"
    ));
    tokio::time::timeout(Duration::from_secs(5), session.shutdown())
        .await
        .expect("shutdown must complete within bounded timeout");
    let recorded = std::fs::read_to_string(&log).unwrap();
    let close = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line.trim_start_matches('\u{feff}')).unwrap())
        .find(|message| message["method"] == "session/close")
        .expect("expected session/close");
    assert_eq!(close["params"]["sessionId"], "s-close");
}

#[tokio::test]
async fn reloadable_acp_optional_operations_respect_session_state() {
    let dir = tempfile::tempdir().unwrap();
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"close":{}}}}}"#;
    let new_session = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-reload","configOptions":[{"id":"model","category":"model","type":"select","currentValue":"first","options":[{"value":"first"},{"value":"next"}]}]}}"#;
    let configured = r#"{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","category":"model","type":"select","currentValue":"next","options":[{"value":"first"},{"value":"next"}]}]}}"#;
    let cancelled = r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"cancelled"}}"#;
    let close_ok = r#"{"jsonrpc":"2.0","id":5,"result":{}}"#;
    let (events, mut rx) = mpsc::unbounded_channel();
    let session = Arc::new(
        AcpSession::start_reloadable(
            AcpOptions {
                // The blank response keeps session/prompt pending until session/cancel.
                launch: scripted_acp_launch(
                    dir.path(),
                    &[init, new_session, configured, "", cancelled, close_ok],
                ),
                mcp_servers: vec![],
                permission: PermissionPolicy::Deny,
                model: None,
                instructions: None,
                events,
            },
            None,
            None,
            "test-acp:",
        )
        .await
        .unwrap(),
    );
    assert!(matches!(
        session.set_model(Some("unknown"), None).await,
        Err(CoreError::Agent(_))
    ));
    session.set_model(Some("next"), None).await.unwrap();

    let turn = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("hold").await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = rx.recv().await {
            if matches!(event.kind, SessionEventKind::TurnStarted { .. }) {
                return;
            }
        }
        panic!("event channel closed before turn started");
    })
    .await
    .unwrap();
    assert!(matches!(session.suspend().await, Err(CoreError::Busy(_))));
    assert!(matches!(
        session.set_model(Some("first"), None).await,
        Err(CoreError::Busy(_))
    ));
    session.interrupt().await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(outcome.stop_reason, crossagents_core::StopReason::Cancelled);
    session.suspend().await.unwrap();

    let recorded = std::fs::read_to_string(dir.path().join("acp.log")).unwrap();
    let methods: Vec<Value> = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line.trim_start_matches('\u{feff}')).unwrap())
        .map(|message| message["method"].clone())
        .collect();
    assert_eq!(
        methods,
        vec![
            json!(method::INITIALIZE),
            json!(method::SESSION_NEW),
            json!(method::SESSION_SET_CONFIG_OPTION),
            json!(method::SESSION_PROMPT),
            json!(method::SESSION_CANCEL),
            json!(method::SESSION_CLOSE),
        ]
    );
}

#[test]
fn effort_option_matcher_covers_thinking_level_and_aliases() {
    for id in [
        "thought_level",
        "reasoning_effort",
        "effort",
        "thinking",
        "thinking_level",
        "thinkingLevel",
    ] {
        assert!(is_effort_option(id, None), "{id} should match by id");
    }
    for cat in ["thought_level", "reasoning_effort", "effort", "thinking"] {
        assert!(
            is_effort_option("custom", Some(cat)),
            "{cat} should match by category"
        );
    }
    assert!(!is_effort_option("model", Some("model")));
}

#[tokio::test]
async fn tool_updates_require_the_matching_active_session_boundary() {
    let (events, mut rx) = mpsc::unbounded_channel();
    let handler = ClientHandler {
        events,
        permission: PermissionPolicy::Guard,
        permissions: None,
        once_only: false,
        protocol_session_id: std::sync::OnceLock::from(ProtocolSessionId::new("session")),
        active_prompt: Default::default(),
    };
    let update = json!({"sessionId":"session","update":{"sessionUpdate":"tool_call_update","toolCallId":"same","status":"future_terminal"}});
    handler
        .notification(method::SESSION_UPDATE, update.clone())
        .await;
    let SessionEventKind::ToolObserved { observation } = rx.try_recv().unwrap().kind else {
        panic!("orphan");
    };
    assert_eq!(observation.identity.turn, DriverTurnRef::Unknown);
    *crate::lock_unpoisoned(&handler.active_prompt) = Some(7);
    handler.notification(method::SESSION_UPDATE, update).await;
    let SessionEventKind::ToolObserved { observation } = rx.try_recv().unwrap().kind else {
        panic!("update");
    };
    assert_eq!(observation.identity.turn, DriverTurnRef::SerialPrompt);
    assert_eq!(observation.identity.request_id.as_deref(), Some("7"));
    assert!(matches!(
        observation.event,
        DriverToolEvent::Updated {
            lifecycle: Some(ToolLifecycle::Terminal {
                outcome: ToolOutcome::Unknown { .. }
            }),
            ..
        }
    ));
}

/// The real JSON-RPC reader must close the old prompt boundary before reading
/// a notification immediately following its response, even if the prompt task
/// has not yet been scheduled to process that response.
#[tokio::test]
async fn prompt_reply_closes_tool_identity_before_the_next_wire_frame() {
    let dir = tempfile::tempdir().unwrap();
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#;
    let session = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"session"}}"#;
    let start = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"session","update":{"sessionUpdate":"tool_call","toolCallId":"same","status":"in_progress"}}}"#;
    let end = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"session","update":{"sessionUpdate":"tool_call_update","toolCallId":"same","status":"completed"}}}"#;
    let response = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#;
    let frames = format!(
        "{start}
{response}
{end}"
    );
    let (events, mut rx) = mpsc::unbounded_channel();
    let session = AcpSession::start(AcpOptions {
        launch: scripted_acp_launch(dir.path(), &[init, session, &frames]),
        mcp_servers: vec![],
        permission: PermissionPolicy::Deny,
        model: None,
        instructions: None,
        events,
    })
    .await
    .unwrap();
    session.prompt("fixture").await.unwrap();
    let observations = tokio::time::timeout(Duration::from_secs(5), async {
        let mut observations = Vec::new();
        while let Some(event) = rx.recv().await {
            if let SessionEventKind::ToolObserved { observation } = event.kind {
                observations.push(observation);
                if observations.len() == 2 {
                    break;
                }
            }
        }
        observations
    })
    .await
    .unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0].identity.call_id.as_deref(), Some("same"));
    assert_eq!(observations[0].identity.request_id.as_deref(), Some("3"));
    assert_eq!(observations[0].identity.turn, DriverTurnRef::SerialPrompt);
    assert_eq!(observations[1].identity.call_id.as_deref(), Some("same"));
    assert_eq!(observations[1].identity.request_id, None);
    assert_eq!(observations[1].identity.turn, DriverTurnRef::Unknown);
    session.shutdown().await;
}
