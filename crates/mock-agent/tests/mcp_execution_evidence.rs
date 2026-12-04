//! Real stdio MCP, authenticated HTTP and durable SQLite execution receipts.

mod common;

use common::TestHub;
use common::mcp::{McpStdio, metadata, receipt_events};
use crossagents_core::tool_lifecycle::{
    RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{EventKind, NoteScope};
use serde_json::json;

#[tokio::test]
async fn one_mutation_one_durable_receipt_across_rpc_and_http_replay_and_restart() {
    let test = TestHub::start().await;
    let agent = test.add_team_agent("receipt", None).await;
    let work = common::work::insert_group(&test, "receipt fixture", agent.cwd.clone(), agent.id, vec![]).await.id;
    let token = test.hub.issue_agent_token(agent.id).await;
    let mut stdio = McpStdio::start(&test.base, &token).await;
    let arguments = json!({"key":"receipt-fixture","text":"private fixture value","scope":"team"});
    let response = stdio
        .request(
            2,
            "tools/call",
            json!({"name":"note_write","arguments":arguments}),
        )
        .await;
    let (request, outcome) = metadata(&response);
    assert_eq!(
        outcome,
        ToolOutcome::Succeeded {
            evidence: SuccessEvidence::McpResult
        }
    );
    assert_eq!(response["isError"], false);
    let duplicate = stdio.request(2, "tools/call", json!({"name":"note_write","arguments":{"key":"receipt-fixture","text":"overwrite","scope":"team"}})).await;
    assert_eq!(
        metadata(&duplicate),
        (
            request,
            ToolOutcome::Unknown {
                evidence: UnknownEvidence::McpOutcomeUnconfirmed
            }
        )
    );
    assert_eq!(duplicate["isError"], true);
    let refused = stdio
        .request(
            3,
            "tools/call",
            json!({"name":"note_write","arguments":{"key":"","text":"ignored","scope":"team"}}),
        )
        .await;
    let (refused_id, outcome) = metadata(&refused);
    assert_ne!(refused_id, request);
    assert_eq!(
        outcome,
        ToolOutcome::Refused {
            evidence: RefusalEvidence::McpBusinessRefused
        }
    );
    assert_eq!(
        refused["_meta"]["crossagents.dev/evidence"]["api_error_code"],
        "conflict"
    );
    let refused_events = receipt_events(&test.hub, agent.id, refused_id).await;
    assert!(matches!(
        &refused_events[2],
        EventKind::AgentMcpExecution {
            lifecycle: ToolLifecycle::Terminal {
                outcome: ToolOutcome::Refused {
                    evidence: RefusalEvidence::McpBusinessRefused
                }
            },
            ..
        }
    ));
    let unknown_tool = stdio
        .request(
            4,
            "tools/call",
            json!({"name":"unregistered-fixture-label","arguments":{}}),
        )
        .await;
    let (unknown_id, _) = metadata(&unknown_tool);
    let unknown_events = receipt_events(&test.hub, agent.id, unknown_id).await;
    assert_eq!(unknown_events.len(), 2);
    assert!(
        unknown_events
            .iter()
            .all(|event| matches!(event, EventKind::AgentMcpRequest { tool: None, .. }))
    );
    assert!(
        !serde_json::to_string(&unknown_events)
            .unwrap()
            .contains("unregistered-fixture-label")
    );
    let wire_id = serde_json::to_value(request).unwrap();
    let replay = test
        .client
        .post(format!("{}/v1/me/tools/note_write", test.base))
        .bearer_auth(&token)
        .header("x-crossagents-mcp-request-id", wire_id.as_str().unwrap())
        .json(&json!({"key":"receipt-fixture","text":"overwrite","scope":"team"}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 504);
    let events = receipt_events(&test.hub, agent.id, request).await;
    assert_eq!(
        events.len(),
        4,
        "exactly one pending, running and each terminal"
    );
    assert!(
        matches!(&events[0], EventKind::AgentMcpRequest { key, lifecycle:ToolLifecycle::Pending, .. } if key.agent_id == agent.id && key.session_instance_id.is_none())
    );
    let EventKind::AgentMcpExecution {
        key,
        lifecycle: ToolLifecycle::Running,
        ..
    } = &events[1]
    else {
        panic!("execution must start before it returns")
    };
    assert!(
        matches!(&events[2], EventKind::AgentMcpExecution { key: same, lifecycle:ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { .. } }, .. } if same == key)
    );
    let evidence_json = serde_json::to_string(&events).unwrap();
    assert!(!evidence_json.contains("private fixture value"));
    assert!(!evidence_json.contains(&token));
    let note = test
        .hub
        .bus
        .store()
        .get_note(NoteScope::Team, None, Some(work), "receipt-fixture")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.text, "private fixture value");
    stdio.child.kill().await.unwrap();
    drop(stdio);
    let TestHub {
        hub,
        paths,
        home: _home,
        permit: _permit,
        client,
        ..
    } = test;
    hub.shutdown();
    hub.wait().await.unwrap();
    let hub = crossagents_hub::start(crossagents_hub::HubConfig::new(paths, 0))
        .await
        .unwrap();
    // Authentication is still enforced. A newly issued credential for the same actor
    // cannot turn the old request into another actual execution.
    let token = hub.issue_agent_token(agent.id).await;
    let replay = client
        .post(format!("http://{}/v1/me/tools/note_write", hub.addr))
        .bearer_auth(token)
        .header("x-crossagents-mcp-request-id", wire_id.as_str().unwrap())
        .json(&json!({"key":"receipt-fixture","text":"overwrite","scope":"team"}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 504);
    assert_eq!(
        serde_json::to_value(receipt_events(&hub, agent.id, request).await).unwrap(),
        serde_json::to_value(&events).unwrap()
    );
    assert_eq!(
        hub.bus
            .store()
            .get_note(NoteScope::Team, None, Some(work), "receipt-fixture")
            .await
            .unwrap()
            .unwrap()
            .text,
        "private fixture value"
    );
    hub.shutdown();
    hub.wait().await.unwrap();
}

#[tokio::test]
async fn killing_stdio_caller_does_not_cancel_a_detached_browser_result() {
    let test = TestHub::start().await;
    let agent = test.add_agent("detached", None).await;
    let token = test.hub.issue_agent_token(agent.id).await;
    let _viewer = test.get("/v1/events?live=true&browser=true").await;
    let mut watcher = test.watch().await;
    let mut stdio = McpStdio::start(&test.base, &token).await;
    stdio.write(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser_tabs","arguments":{}}})).await;
    let started = watcher.until("execution started", |event| matches!(&event.kind, EventKind::AgentMcpExecution { key, lifecycle:ToolLifecycle::Running, .. } if key.request.agent_id == agent.id)).await;
    let EventKind::AgentMcpExecution { key, .. } = started.kind else {
        unreachable!()
    };
    let browser = watcher.until("existing browser execution", |event| matches!(&event.kind, EventKind::BrowserRequest { agent: caller, tool, .. } if caller.id == agent.id && tool == "browser_tabs")).await;
    let EventKind::BrowserRequest { id, .. } = browser.kind else {
        unreachable!()
    };
    let wire_id = serde_json::to_value(key.request.request_id).unwrap();
    let replay = test
        .client
        .post(format!("{}/v1/me/tools/browser_tabs", test.base))
        .bearer_auth(&token)
        .header("x-crossagents-mcp-request-id", wire_id.as_str().unwrap())
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 504);
    stdio.child.kill().await.unwrap();
    drop(stdio);
    watcher.until("caller disconnected", |event| matches!(&event.kind, EventKind::AgentMcpCallerDisconnected { key: request } if request == &key.request)).await;
    test.post(&format!("/v1/browser/requests/{id}/claim"), json!({}))
        .await
        .error_for_status()
        .unwrap();
    test.post(
        &format!("/v1/browser/requests/{id}/result"),
        json!({"ok":true,"output":[]}),
    )
    .await
    .error_for_status()
    .unwrap();
    watcher.until("confirmed terminal despite disconnection", |event| matches!(&event.kind, EventKind::AgentMcpExecution { key: actual, lifecycle: ToolLifecycle::Terminal { outcome:ToolOutcome::Succeeded { .. } }, .. } if actual == &key)).await;
    watcher.until("request transport unknown", |event| matches!(&event.kind, EventKind::AgentMcpRequest { key: actual, lifecycle: ToolLifecycle::Terminal { outcome: ToolOutcome::Unknown { evidence:UnknownEvidence::McpTransportLost } }, .. } if actual == &key.request)).await;
    assert_eq!(
        receipt_events(&test.hub, agent.id, key.request.request_id)
            .await
            .len(),
        5
    );
    drop(_viewer);
    drop(watcher);
    test.hub.shutdown();
    test.hub.wait().await.unwrap();
}
