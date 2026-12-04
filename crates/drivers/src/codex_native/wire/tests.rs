use std::collections::BTreeMap;

use crossagents_core::driver::{
    CommandInvocation, DriverKind, DriverToolEvent, DriverToolIdentity, DriverToolObservation,
    DriverTurnRef,
};
use crossagents_core::tool_lifecycle::{
    RefusalEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{
    FileChange, McpServerSpec, OutputStream, PermissionDecision, SessionEventKind, StopReason,
    ToolDetail,
};
use serde_json::{Value, json};

use super::limits::rate_limits;
use super::*;

#[test]
fn thread_params_carry_settings_and_trusted_mcp() {
    let settings = ThreadSettings {
        model: Some("gpt-6-luna".into()),
        cwd: "/w/a".into(),
        approval_policy: "never".into(),
        sandbox: "danger-full-access".into(),
        mcp_servers: vec![McpServerSpec {
            name: "crossagents".into(),
            command: "/bin/crossagents".into(),
            args: vec!["mcp".into()],
            env: BTreeMap::from([("CROSSAGENTS_AGENT_TOKEN".into(), "t".into())]),
        }],
        service_tier: Some("priority".into()),
    };
    let start = thread_start(&settings, Some("You are w1."));
    assert_eq!(start["model"], "gpt-6-luna");
    assert_eq!(start["developerInstructions"], "You are w1.");
    assert_eq!(start["serviceTier"], "priority");
    let server = &start["config"]["mcp_servers"]["crossagents"];
    assert_eq!(server["command"], "/bin/crossagents");
    assert_eq!(server["env"]["CROSSAGENTS_AGENT_TOKEN"], "t");
    assert_eq!(server["default_tools_approval_mode"], "approve");
    assert_eq!(start["config"]["features"]["apps"], false);

    let fork = thread_fork("t1", Some("turn-1"), &settings, None);
    assert_eq!(fork["lastTurnId"], "turn-1");
    assert_eq!(fork["sandbox"], "danger-full-access");
    assert!(fork["config"]["mcp_servers"]["crossagents"].is_object());
    assert!(fork.get("developerInstructions").is_none());

    let resume = thread_resume(
        "t1",
        &ThreadSettings {
            model: None,
            service_tier: None,
            ..settings
        },
    );
    assert_eq!(resume["threadId"], "t1");
    assert!(resume.get("model").is_none());
    assert!(resume.get("serviceTier").is_none());
}

#[test]
fn translates_a_turn() {
    let delta = json!({ "threadId": "t", "turnId": "u", "itemId": "m", "delta": "PO" });
    assert_eq!(
        translate(method::AGENT_MESSAGE_DELTA, &delta),
        [SessionEventKind::Output {
            stream: OutputStream::Text,
            text: "PO".into()
        }]
    );
    let started = json!({ "threadId": "t", "turn": { "id": "u", "status": "inProgress" } });
    assert_eq!(
        translate(method::TURN_STARTED, &started),
        [SessionEventKind::TurnStarted {
            turn_id: Some("u".into())
        }]
    );
    let done = json!({ "threadId": "t", "turn": { "id": "u", "status": "interrupted" } });
    assert_eq!(
        translate(method::TURN_COMPLETED, &done),
        [SessionEventKind::TurnCompleted {
            turn_id: Some("u".into()),
            stop_reason: StopReason::Cancelled
        }]
    );
    let usage = json!({ "threadId": "t", "turnId": "u", "tokenUsage": {
        "total": { "totalTokens": 45269, "inputTokens": 45203, "cachedInputTokens": 29696, "cacheWriteInputTokens": 19, "outputTokens": 66, "reasoningOutputTokens": 0 },
        "last": { "totalTokens": 15167, "inputTokens": 15161, "cachedInputTokens": 14848, "cacheWriteInputTokens": 0, "outputTokens": 6, "reasoningOutputTokens": 0 },
        "modelContextWindow": 258400 } });
    let [
        SessionEventKind::Usage {
            used, size, tokens, ..
        },
    ] = &translate(method::TOKEN_USAGE, &usage)[..]
    else {
        panic!("no usage")
    };
    assert_eq!((*used, *size), (15167, 258400));
    assert_eq!(tokens.as_ref().unwrap().cached_input, 29696);
    assert_eq!(tokens.as_ref().unwrap().cache_write_input, 19);
}

fn tool_identity(id: &str) -> DriverToolIdentity {
    DriverToolIdentity {
        session_id: Some("t".into()),
        turn: DriverTurnRef::Vendor {
            turn_id: "u".into(),
        },
        request_id: None,
        call_id: Some(id.into()),
    }
}

#[test]
fn translates_tool_items_and_diffs() {
    let cmd = json!({ "threadId": "t", "turnId": "u", "item": {
        "type": "commandExecution", "id": "exec-1", "command": "ls", "status": "inProgress" } });
    assert_eq!(
        translate(method::ITEM_STARTED, &cmd),
        [
            tool_identity("exec-1").observe(DriverToolEvent::Started {
                title: "ls".into(),
                kind: Some("execute".into()),
                lifecycle: ToolLifecycle::Running,
            }),
            tool_identity("exec-1").observe(DriverToolEvent::DetailSnapshot {
                detail: ToolDetail {
                    command: Some("ls".into()),
                    ..ToolDetail::default()
                },
            }),
        ]
    );
    let edit = json!({ "threadId": "t", "turnId": "u", "item": {
        "type": "fileChange", "id": "exec-2", "status": "declined",
        "changes": [{ "path": "/w/a.txt", "kind": { "type": "add" }, "diff": "x\n" }] } });
    let change = FileChange {
        path: "/w/a.txt".into(),
        kind: "add".into(),
        diff: "x
"
        .into(),
    };
    assert_eq!(
        translate(method::ITEM_COMPLETED, &edit),
        [
            tool_identity("exec-2").observe(DriverToolEvent::DetailSnapshot {
                detail: ToolDetail {
                    changes: vec![change],
                    ..ToolDetail::default()
                }
            }),
            tool_identity("exec-2").observe(DriverToolEvent::Updated {
                title: Some("Edit /w/a.txt".into()),
                lifecycle: Some(ToolLifecycle::Terminal {
                    outcome: ToolOutcome::Refused {
                        evidence: RefusalEvidence::VendorDeclined {
                            driver: DriverKind::CodexNative
                        }
                    },
                }),
            })
        ]
    );
    let message = json!({ "threadId": "t", "turnId": "u", "item": { "type": "agentMessage", "id": "m", "text": "hi" } });
    assert!(translate(method::ITEM_COMPLETED, &message).is_empty());
    let diff = json!({ "threadId": "t", "turnId": "u", "diff": "diff --git a/x b/x\n" });
    assert_eq!(
        translate(method::TURN_DIFF, &diff),
        [SessionEventKind::TurnDiff {
            turn_id: Some("u".into()),
            diff: "diff --git a/x b/x\n".into()
        }]
    );
}

#[test]
fn translates_command_output_and_result() {
    // As codex-cli 0.163 sends them.
    let delta = json!({ "threadId": "t", "turnId": "u", "itemId": "exec-9", "delta": "On branch master
" });
    assert_eq!(
        translate(method::COMMAND_OUTPUT_DELTA, &delta),
        [
            tool_identity("exec-9").observe(DriverToolEvent::OutputDelta {
                text: "On branch master
"
                .into()
            })
        ]
    );
    let done = json!({ "threadId": "t", "turnId": "u", "item": {
        "type": "commandExecution", "id": "exec-9", "command": "git status", "cwd": "/w",
        "status": "completed", "aggregatedOutput": "On branch master
", "exitCode": 0, "durationMs": 25 } });
    let events = translate(method::ITEM_COMPLETED, &done);
    let SessionEventKind::ToolObserved {
        observation:
            DriverToolObservation {
                event: DriverToolEvent::DetailSnapshot { detail },
                ..
            },
    } = &events[0]
    else {
        panic!("no detail: {events:?}")
    };
    assert_eq!(detail.command.as_deref(), Some("git status"));
    assert_eq!(detail.exit_code, Some(0));
    assert_eq!(detail.duration_ms, Some(25));
    assert_eq!(
        detail.output.as_deref(),
        Some(
            "On branch master
"
        )
    );
    let mcp = json!({ "threadId": "t", "turnId": "u", "item": {
        "type": "mcpToolCall", "id": "m1", "server": "crossagents", "tool": "agent_list", "status": "completed",
        "arguments": { "x": 1 }, "result": { "content": [] } } });
    let events = translate(method::ITEM_COMPLETED, &mcp);
    let SessionEventKind::ToolObserved {
        observation:
            DriverToolObservation {
                event: DriverToolEvent::DetailSnapshot { detail },
                ..
            },
    } = &events[0]
    else {
        panic!("no detail: {events:?}")
    };
    assert!(detail.arguments.as_deref().unwrap().contains("\"x\": 1"));
    assert!(detail.result.is_some());
}

#[test]
fn translates_limits_and_errors() {
    let limits = json!({ "rateLimits": { "limitId": "codex", "primary": { "usedPercent": 5, "windowDurationMins": 43200, "resetsAt": 1795131666 },
        "secondary": null, "credits": { "hasCredits": true, "unlimited": false, "balance": "53035.29" }, "planType": "free", "rateLimitReachedType": null } });
    let [SessionEventKind::RateLimits { limits }] =
        &translate(method::RATE_LIMITS, &limits)[..]
    else {
        panic!("no limits")
    };
    assert_eq!(limits.windows.len(), 1);
    assert_eq!(limits.windows[0].window_seconds, Some(43200 * 60));
    assert!(limits.windows[0].resets_at.is_some());
    assert_eq!(limits.plan.as_deref(), Some("free"));
    assert_eq!(
        limits.credits.as_ref().unwrap().balance.as_deref(),
        Some("53035.29")
    );

    let error = json!({ "threadId": "t", "turnId": "u", "willRetry": false, "error": {
        "message": "{\"type\":\"error\",\"status\":400,\"error\":{\"type\":\"invalid_request_error\",\"message\":\"The 'gpt-6-astra' model is not supported when using Codex with a ChatGPT account.\"}}" } });
    assert_eq!(
        translate(method::ERROR, &error),
        [SessionEventKind::Error {
            message: "The 'gpt-6-astra' model is not supported when using Codex with a ChatGPT account.".into()
        }]
    );
    let retry = json!({ "threadId": "t", "willRetry": true, "error": { "message": "stream disconnected" } });
    assert!(matches!(
        &translate(method::ERROR, &retry)[..],
        [SessionEventKind::Warning { .. }]
    ));
}

#[test]
fn a_self_compaction_says_the_context_was_compacted() {
    // The item Codex emits now, and the notification it replaces.
    let item = json!({ "threadId": "t", "turnId": "u", "item": { "id": "comp-1", "type": "contextCompaction" } });
    assert!(matches!(
        &translate(method::ITEM_COMPLETED, &item)[..],
        [SessionEventKind::Compacted]
    ));
    let legacy = json!({ "threadId": "t", "turnId": "u" });
    assert!(matches!(
        &translate(method::THREAD_COMPACTED, &legacy)[..],
        [SessionEventKind::Compacted]
    ));
    // A compaction item is not a tool call.
    assert!(
        translate(
            method::ITEM_STARTED,
            &json!({ "threadId": "t", "item": { "id": "comp-1", "type": "contextCompaction" } })
        )
        .is_empty()
    );
}

#[test]
fn permission_requests_and_answers() {
    let params = json!({ "kind": "command", "threadId": "t", "turnId": "u", "itemId": "exec-8",
        "command": "powershell -Command 'echo probe > made.txt'", "cwd": "/w",
        "availableDecisions": ["accept", "cancel"] });
    let request = permission_request("123", method::COMMAND_APPROVAL, &params).unwrap();
    assert_eq!(request.kind, "command");
    assert_eq!(request.id, "123");
    assert_eq!(request.turn_id.as_deref(), Some("u"));
    assert!(request.title.contains("made.txt"));
    assert_eq!(
        request.command,
        Some(CommandInvocation::Shell(
            "powershell -Command 'echo probe > made.txt'".into()
        ))
    );
    for (decision, answer) in [
        (PermissionDecision::Allow, "accept"),
        (PermissionDecision::AllowForSession, "acceptForSession"),
        (PermissionDecision::Deny, "decline"),
        (PermissionDecision::Cancel, "cancel"),
    ] {
        let (value, given) = permission_response(method::COMMAND_APPROVAL, &params, decision);
        assert_eq!(value["decision"], answer);
        assert_eq!(given, decision);
    }

    let perms = json!({ "threadId": "t", "turnId": "u", "itemId": "p", "cwd": "/w", "reason": "network",
        "permissions": { "network": { "enabled": true }, "fileSystem": null } });
    let (value, _) = permission_response(
        method::PERMISSIONS_APPROVAL,
        &perms,
        PermissionDecision::AllowForSession,
    );
    assert_eq!(value["scope"], "session");
    assert_eq!(
        value["permissions"],
        json!({ "network": { "enabled": true } })
    );

    let (value, given) = permission_response(
        method::MCP_ELICITATION,
        &json!({}),
        PermissionDecision::Allow,
    );
    assert_eq!(value["action"], "decline");
    assert_eq!(given, PermissionDecision::Deny);
    assert!(permission_request("123", "item/tool/call", &json!({})).is_none());
}

#[test]
fn permission_command_approval_preserves_invocation_without_guessing_from_reason() {
    let argv = [
        "/bin/zsh",
        "-lc",
        "cat .github/workflows/ci.yml; git push origin main",
    ];
    let request = permission_request(
        "123",
        method::LEGACY_EXEC_APPROVAL,
        &json!({"command": argv}),
    )
    .unwrap();
    assert_eq!(
        request.command,
        Some(CommandInvocation::Argv(argv.map(str::to_owned).to_vec()))
    );
    let text = "cat .github/workflows/ci.yml\ngit push origin main";
    let request =
        permission_request("123", method::COMMAND_APPROVAL, &json!({"command": text})).unwrap();
    assert_eq!(request.command, Some(CommandInvocation::Shell(text.into())));
    for kind in ["writeStdin", "humanCommand", "unknown"] {
        let request = permission_request(
            "123",
            method::COMMAND_APPROVAL,
            &json!({"kind": kind, "command": "git status"}),
        )
        .unwrap();
        assert!(request.command.is_none());
    }
    for (method, command) in [
        (method::COMMAND_APPROVAL, json!(null)),
        (method::COMMAND_APPROVAL, json!(" ")),
        (
            method::COMMAND_APPROVAL,
            json!(["/bin/cat", ".github/workflows/ci.yml"]),
        ),
        (
            method::LEGACY_EXEC_APPROVAL,
            json!("/bin/cat .github/workflows/ci.yml"),
        ),
        (method::LEGACY_EXEC_APPROVAL, json!([])),
        (method::LEGACY_EXEC_APPROVAL, json!(["", "file"])),
        (
            method::LEGACY_EXEC_APPROVAL,
            json!(["/bin/cat", 42, ".github/workflows/ci.yml"]),
        ),
    ] {
        let request = permission_request("123", method,
            &json!({"command": command, "reason": "cat .github/workflows/ci.yml", "commandActions": [{"type": "read", "command": "cat .github/workflows/ci.yml", "name": "ci.yml", "path": ".github/workflows/ci.yml"}]}),
        )
        .unwrap();
        assert_eq!(request.title, "cat .github/workflows/ci.yml");
        assert!(request.command.is_none());
    }
}

#[test]
fn policies_follow_permission_and_config() {
    use crossagents_core::PermissionPolicy;
    assert_eq!(
        policies(&json!({}), PermissionPolicy::Bypass),
        ("danger-full-access".into(), "never".into())
    );
    assert_eq!(
        policies(&json!({}), PermissionPolicy::Deny),
        ("workspace-write".into(), "on-request".into())
    );
    assert_eq!(
        policies(
            &json!({ "sandbox": "read-only", "approval": "untrusted" }),
            PermissionPolicy::Bypass
        ),
        ("read-only".into(), "untrusted".into())
    );
}

mod limit_tests {
    use super::*;

    #[test]
    fn full_reads_list_every_limit_and_the_reset_credits() {
        // As codex-cli 0.163 answers account/rateLimits/read, with a second, model-specific limit.
        let window = |used: u32| json!({ "usedPercent": used, "windowDurationMins": 300, "resetsAt": 1795131666 });
        let limit = |id: &str, name: Value, model: Value, used| {
            json!({ "limitId": id, "limitName": name, "normalModelSlug": model,
                    "primary": window(used), "secondary": null, "planType": "plus",
                    "rateLimitReachedType": null, "spendControlReached": false })
        };
        let result = json!({
            "rateLimits": limit("codex", Value::Null, Value::Null, 8),
            "rateLimitsByLimitId": {
                "zz-luna": limit("zz-luna", json!("GPT-6-Luna"), json!("gpt-6-luna"), 40),
                "codex": limit("codex", Value::Null, Value::Null, 8)
            },
            "rateLimitResetCredits": { "availableCount": 1, "credits": [
                { "id": "R1", "title": "Full reset (Monthly)", "status": "available", "expiresAt": 1792700868 }
            ]}
        });
        let limits = rate_limits_read(&result).unwrap();
        let ids: Vec<&str> = limits.by_limit.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["codex", "zz-luna"], "the main limit first");
        assert_eq!(limits.by_limit[1].model.as_deref(), Some("gpt-6-luna"));
        assert_eq!(limits.by_limit[1].windows[0].used_percent, 40.0);
        let credits = limits.reset_credits.unwrap();
        assert_eq!(credits.len(), 1);
        assert_eq!(credits[0].title, "Full reset (Monthly)");
        assert!(credits[0].expires_at.is_some());
        // A per-call update carries only the limit in use, and no credits.
        let update = rate_limits(&limit("codex", Value::Null, Value::Null, 9));
        assert_eq!(update.by_limit.len(), 1);
        assert!(update.reset_credits.is_none());
    }
}

mod attachment_tests {
    use super::*;
    use crossagents_core::{Attachment, Prompt};

    #[test]
    fn images_go_by_path_and_text_inline() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        std::fs::write(&png, b"img").unwrap();
        let pdf = dir.path().join("b.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let prompt = Prompt {
            text: "see".into(),
            attachments: vec![
                Attachment {
                    id: "1".into(),
                    name: "a.png".into(),
                    mime: "image/png".into(),
                    size: 3,
                    path: png.clone(),
                },
                Attachment {
                    id: "2".into(),
                    name: "b.pdf".into(),
                    mime: "application/pdf".into(),
                    size: 4,
                    path: pdf,
                },
            ],
        };
        let params = turn_start("t", &prompt, None, None, None);
        let input = params["input"].as_array().unwrap();
        assert_eq!(input[0]["text"], "see");
        assert_eq!(input[1], json!({ "type": "localImage", "path": png }));
        assert!(
            input[2]["text"]
                .as_str()
                .unwrap()
                .starts_with("[attached file: b.pdf")
        );
    }

    #[test]
    fn turn_steer_names_the_turn_it_belongs_to() {
        let prompt = crossagents_core::Prompt::text("go on");
        let params = turn_steer("thread", &prompt, "turn-1");
        assert_eq!(params["threadId"], "thread");
        assert_eq!(params["expectedTurnId"], "turn-1");
        assert_eq!(params["input"][0]["text"], "go on");
    }
}

#[test]
fn tool_completion_without_status_and_reused_id_preserves_turn_identity() {
    let started = json!({"threadId":"t","turnId":"turn-a","item":{"type":"commandExecution","id":"same","status":"inProgress"}});
    let finished = json!({"threadId":"t","turnId":"turn-b","item":{"type":"commandExecution","id":"same","aggregatedOutput":"success"}});
    let first = translate(method::ITEM_STARTED, &started);
    let second = translate(method::ITEM_COMPLETED, &finished);
    let SessionEventKind::ToolObserved { observation: a } = &first[0] else {
        panic!("start");
    };
    let SessionEventKind::ToolObserved { observation: b } = second.last().unwrap() else {
        panic!("completion");
    };
    assert_ne!(a.identity, b.identity);
    assert_eq!(b.identity.call_id, Some("same".into()));
    assert_eq!(
        b.event,
        DriverToolEvent::Updated {
            title: Some(String::new()),
            lifecycle: Some(ToolLifecycle::Terminal {
                outcome: ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorMissingOutcome {
                        driver: DriverKind::CodexNative
                    }
                },
            }),
        }
    );
    let missing = json!({"threadId":"t","item":{"type":"commandExecution","status":"completed"}});
    let observations = translate(method::ITEM_COMPLETED, &missing);
    let SessionEventKind::ToolObserved { observation } = observations.last().unwrap() else {
        panic!("orphan");
    };
    assert_eq!(observation.identity.turn, DriverTurnRef::Unknown);
    assert_eq!(observation.identity.call_id, None);
}
