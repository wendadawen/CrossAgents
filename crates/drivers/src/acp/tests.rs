use crossagents_core::{OutputStream, SessionEventKind, ToolStatus};
use serde_json::json;

use super::events::{choose_permission, parse_detail, parse_update};
use super::session::bypass_mode;
use super::wire::{PermissionOption, PermissionOutcome, SessionMode};
use super::*;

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
            .map(|id| SessionMode {
                id: (*id).into(),
                name: String::new(),
            })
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
        Some(SessionEventKind::ToolCall {
            status: ToolStatus::InProgress,
            ..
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
    let Some(SessionEventKind::ToolDetail { detail, .. }) = parse_detail(&edit) else {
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
    let Some(SessionEventKind::ToolDetail { detail, .. }) = parse_detail(&shell) else {
        panic!("no detail")
    };
    assert_eq!(detail.command.as_deref(), Some("ls -la"));
    assert_eq!(detail.output.as_deref(), Some("a.txt"));
    assert!(
        parse_detail(&json!({ "sessionUpdate": "tool_call", "toolCallId": "x" })).is_none()
    );
}
