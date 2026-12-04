use chrono::Utc;
use ts_rs::TS;

use super::*;

#[test]
fn agent_roster_wire_format_is_the_agent_plus_extras() {
    use crossagents_core::{AgentNow, DeliveryState, DeliveryStatus, NowKind, SessionDomain, WorkId};

    let timestamp = Utc::now();
    let agent = |name: &str| Agent {
        id: crossagents_core::AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "cursor".into(),
        driver: None,
        model: None,
        home: Default::default(),
        cwd: Default::default(),
        config: serde_json::json!({}),
        status: crossagents_core::AgentStatus::Idle,
        created_at: timestamp,
        updated_at: timestamp,
        topic: None,
        archived_at: None,
    };
    let work = WorkId::new();
    let mut entries = Vec::new();
    let mut expected = Vec::new();
    for (i, (cursor, cursor_wire, kind, kind_wire)) in [
        (CursorMcpStatus::Controlled, "controlled", NowKind::Lead, "lead"),
        (CursorMcpStatus::ExplicitBypassRequired, "explicit_bypass_required", NowKind::Working, "working"),
        (CursorMcpStatus::HeadlessHistory, "headless_history", NowKind::Reviewing, "reviewing"),
        (CursorMcpStatus::InvalidAcpId, "invalid_acp_id", NowKind::Lead, "lead"),
        (CursorMcpStatus::AcpResumeRestricted, "acp_resume_restricted", NowKind::Working, "working"),
        (CursorMcpStatus::AcpEligible, "acp_eligible", NowKind::Reviewing, "reviewing"),
    ].into_iter().enumerate() {
        let agent = agent(&format!("member-{i}"));
        let run_id = crossagents_core::RunId::new();
        let task_key = (kind != NowKind::Lead).then(|| format!("task-{i}"));
        let entry = RosterEntry {
            agent,
            session_domain: SessionDomain::Team,
            team_work_id: Some(work),
            last_activity_at: Some(timestamp),
            unusable: Some("unavailable".into()),
            unguarded: true,
            cursor_mcp: Some(cursor),
            delivery: DeliveryStatus { state: DeliveryState::Turn, queued: 2 },
            now: Some(AgentNow { kind, run_id, run_title: "Login".into(), task_key: task_key.clone() }),
        };
        let mut wire = serde_json::to_value(&entry.agent).unwrap();
        wire.as_object_mut().unwrap().extend(serde_json::json!({
            "session_domain": "team", "team_work_id": work, "last_activity_at": timestamp,
            "unusable": "unavailable", "unguarded": true, "cursor_mcp": cursor_wire,
            "delivery": {"state":"turn", "queued":2},
            "now": {"kind":kind_wire, "run_id":run_id, "run_title":"Login", "task_key":task_key}
        }).as_object().unwrap().clone());
        entries.push(entry);
        expected.push(wire);
    }
    for (name, domain, domain_wire) in [
        ("solo", SessionDomain::Solo, "solo"),
        ("staged", SessionDomain::Team, "team"),
    ] {
        let entry = RosterEntry {
            agent: agent(name), session_domain: domain, team_work_id: None,
            last_activity_at: None, unusable: None, unguarded: false, cursor_mcp: None,
            delivery: DeliveryStatus::default(), now: None,
        };
        let mut wire = serde_json::to_value(&entry.agent).unwrap();
        wire.as_object_mut().unwrap().extend(serde_json::json!({
            "session_domain": domain_wire, "team_work_id": null, "last_activity_at": null,
            "unguarded": false, "delivery": {"state":"idle", "queued":0}, "now": null
        }).as_object().unwrap().clone());
        entries.push(entry);
        expected.push(wire);
    }
    let mut response = ListAgentsResponse { agents: entries };
    assert_eq!(serde_json::to_value(&response).unwrap(), serde_json::json!({"agents":expected}));
    response.agents.reverse();
    expected.reverse();
    let reordered = serde_json::json!({"agents":expected});
    assert_eq!(serde_json::to_value(&response).unwrap(), reordered);
    assert_eq!(serde_json::from_value::<ListAgentsResponse>(reordered).unwrap(), response);
}

#[test]
fn agent_roster_binding_uses_generated_entry_and_enums() {
    let cfg = ts_rs::Config::from_env();
    let roster = ListAgentsResponse::export_to_string(&cfg).unwrap();
    assert!(roster.contains("agents: Array<RosterEntry>"));
    let entry = RosterEntry::export_to_string(&cfg).unwrap();
    for field in [
        "session_domain: SessionDomain", "team_work_id: WorkId | null",
        "last_activity_at: string | null", "unusable?: string", "unguarded: boolean",
        "cursor_mcp?: CursorMcpStatus", "delivery: DeliveryStatus", "now: AgentNow | null",
    ] {
        assert!(entry.contains(field), "missing {field}: {entry}");
    }
    let now = crossagents_core::AgentNow::export_to_string(&cfg).unwrap();
    assert!(now.contains("kind: NowKind"));
}

/// Core types are not `#[ts(export)]` themselves; export them (and everything they
/// reference) from here so all bindings come from one place.
#[test]
fn export_core_bindings() {
    let cfg = ts_rs::Config::from_env();
    Event::export_all(&cfg).unwrap();
    crossagents_core::RoundSource::export_all(&cfg).unwrap();
    crossagents_core::RoundNotice::export_all(&cfg).unwrap();
    crossagents_core::CarriedNotice::export_all(&cfg).unwrap();
    Device::export_all(&cfg).unwrap();
    crossagents_core::Task::export_all(&cfg).unwrap();
    crossagents_core::Run::export_all(&cfg).unwrap();
    crossagents_core::RunHistory::export_all(&cfg).unwrap();
    crossagents_core::PermissionPolicy::export_all(&cfg).unwrap();
    crossagents_core::SessionSearchHit::export_all(&cfg).unwrap();
}

/// The list `/v1/info` carries.
#[test]
fn hub_info_lists_its_entries() {
    let info = HubInfo {
        hub_id: "hub-test-1".into(),
        version: "0.2.6".into(),
        commit: None,
        debug: false,
        api: API_VERSION.into(),
        pid: 1,
        home: "/tmp".into(),
        started_at: Utc::now(),
        features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
        machine: Some(HubMachine {
            os: DeviceOs::Macos,
            hostname: "mini".into(),
        }),
        fresh_start: None,
        summary: Some(HubActivitySummary {
            waiting_count: 2,
            running_count: 1,
        }),
    };
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["hub_id"], "hub-test-1");
    assert_eq!(json["api"], "v4");
    assert_eq!(
        json["machine"],
        serde_json::json!({"os": "macos", "hostname": "mini"})
    );
    assert_eq!(
        json["features"],
        serde_json::json!(["work", "apply", "devices", "link"])
    );
    assert_eq!(
        json["summary"],
        serde_json::json!({"waiting_count": 2, "running_count": 1})
    );
}

#[test]
fn create_agent_request_defaults() {
    let req: CreateAgentRequest =
        serde_json::from_str(r#"{"name":"a","plugin":"claude","cwd":"."}"#)
            .unwrap();
    assert_eq!(req.driver, None);
    assert!(req.config.is_null());
}

#[test]
fn api_error_shape() {
    let json = serde_json::to_value(ApiError::new(ErrorCode::NotFound, "nope")).unwrap();
    assert_eq!(json["error"]["code"], "not_found");
    assert!(json["error"].get("reason").is_none());
    let refused = serde_json::to_value(
        ApiError::new(ErrorCode::AgentError, "write failed")
            .with_reason(QueuedReason::SteerWriteFailed),
    )
    .unwrap();
    assert_eq!(refused["error"]["reason"], "steer_write_failed");
}

#[test]
fn model_selection_serializes_with_mode_tag() {
    let all = serde_json::to_value(ModelSelection::All).unwrap();
    assert_eq!(all, serde_json::json!({ "mode": "all" }));
    assert_eq!(
        serde_json::from_value::<ModelSelection>(all).unwrap(),
        ModelSelection::All
    );

    let none = serde_json::to_value(ModelSelection::None).unwrap();
    assert_eq!(none, serde_json::json!({ "mode": "none" }));
    assert_eq!(
        serde_json::from_value::<ModelSelection>(none).unwrap(),
        ModelSelection::None
    );

    let selected = serde_json::to_value(ModelSelection::Selected(vec!["opus".into()])).unwrap();
    assert_eq!(
        selected,
        serde_json::json!({ "mode": "selected", "models": ["opus"] })
    );
    assert_eq!(
        serde_json::from_value::<ModelSelection>(selected).unwrap(),
        ModelSelection::Selected(vec!["opus".into()])
    );
}

/// Every reason code reads as its snake_case name in the API and is exported for
/// clients: a client maps each one to its own sentence, and shows an unknown one raw
#[test]
fn queued_reasons_are_enumerated_everywhere() {
    let all = [
        (QueuedReason::TurnRunning, "turn_running"),
        (QueuedReason::OwnerQueueAhead, "owner_queue_ahead"),
        (QueuedReason::RuntimeNoSteer, "runtime_no_steer"),
        (QueuedReason::NoActiveTurn, "no_active_turn"),
        (QueuedReason::SteerWriteFailed, "steer_write_failed"),
        (QueuedReason::OutcomeUnknown, "outcome_unknown"),
        (QueuedReason::Archived, "archived"),
        (QueuedReason::AlreadyStarted, "already_started"),
        (QueuedReason::AttachmentRefused, "attachment_refused"),
        (QueuedReason::Empty, "empty"),
    ];
    for (reason, name) in all {
        assert_eq!(serde_json::to_value(reason).unwrap(), name);
    }
    // The export names every one of them, so a client cannot silently miss a code.
    let binding = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/protocol/bindings/QueuedReason.ts"
    ))
    .expect("packages/protocol/bindings/QueuedReason.ts is generated by export_core_bindings");
    for (_, name) in all {
        assert!(
            binding.contains(&format!("\"{name}\"")),
            "{name} in {binding}"
        );
    }
}

#[test]
fn turn_diff_stat_counts_files_and_lines() {
    let diff = "diff --git a/src/auth.rs b/src/auth.rs\n\
                index 1..2 100644\n\
                --- a/src/auth.rs\n\
                +++ b/src/auth.rs\n\
                @@ -1,3 +1,4 @@\n \
                fn a() {}\n\
                -fn b() {}\n\
                +fn b() -> u8 { 1 }\n\
                +--- not a header\n\
                diff --git a/new.txt b/new.txt\n\
                new file mode 100644\n\
                --- /dev/null\n\
                +++ b/new.txt\n\
                @@ -0,0 +1 @@\n\
                +hi\n";
    let stat = TurnDiffStat::from_diff(diff, DiffSource::Hub);
    assert_eq!(stat.files.len(), 2);
    assert_eq!(stat.files[0].path, "src/auth.rs");
    assert_eq!((stat.files[0].added, stat.files[0].removed), (2, 1));
    assert_eq!(stat.files[1].path, "new.txt");
    assert_eq!((stat.added, stat.removed), (3, 1));
    assert_eq!(stat.source, DiffSource::Hub);

    // Codex sometimes sends a bare hunk list for one file.
    let bare = TurnDiffStat::from_diff(
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
        DiffSource::Driver,
    );
    assert_eq!(bare.files.len(), 1);
    assert_eq!(bare.files[0].path, "x");
    assert!(
        TurnDiffStat::from_diff("", DiffSource::Driver)
            .files
            .is_empty()
    );
}

#[test]
fn work_permission_requires_an_explicit_choice() {
    use crate::UpdateWorkPermissionRequest;
    use crossagents_core::PermissionPolicy;
    let guard: UpdateWorkPermissionRequest = serde_json::from_value(serde_json::json!({"permission":"guard"})).unwrap();
    assert_eq!(guard.permission, Some(PermissionPolicy::Guard));
    let default: UpdateWorkPermissionRequest = serde_json::from_value(serde_json::json!({"permission":null})).unwrap();
    assert!(default.permission.is_none());
    for value in [serde_json::json!({}), serde_json::json!({"permission":"invalid"})] {
        assert!(serde_json::from_value::<UpdateWorkPermissionRequest>(value).is_err());
    }
}

#[test]
fn create_work_distinguishes_default_from_omitted_team_permission() {
    use crate::CreateRunRequest;
    use crossagents_core::driver::TeamPermission;
    use serde_json::json;
    let base = json!({"request":"test", "planner":"lead"});
    let omitted: CreateRunRequest = serde_json::from_value(base.clone()).unwrap();
    assert!(omitted.team_permission.is_none());
    assert!(serde_json::to_value(omitted).unwrap().get("team_permission").is_none());
    for (word, expected) in [("default", TeamPermission::Default), ("bypass", TeamPermission::Bypass)] {
        let mut body = base.clone();
        body["team_permission"] = json!(word);
        let request: CreateRunRequest = serde_json::from_value(body).unwrap();
        assert_eq!(request.team_permission, Some(expected));
    }
}

#[test]
fn tool_detail_and_transcript_use_the_same_lifecycle_contract() {
    use crossagents_core::tool_lifecycle::{
        SessionInstanceId, ToolCallKey, ToolLifecycle, ToolOutcome, UnknownEvidence,
    };
    use crossagents_core::{AgentId, MessageId};
    let message_id = MessageId::new();
    let key = ToolCallKey {
        agent_id: AgentId::new(),
        session_instance_id: SessionInstanceId::new(),
        message_id,
        vendor_call_id: "reused".into(),
    };
    let lifecycle = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Unknown {
            evidence: UnknownEvidence::EventStreamLost,
        },
    };
    let item = TranscriptItem::ToolCall {
        key: Some(key.clone()),
        tool_call_id: key.vendor_call_id.clone(),
        title: "Read".into(),
        kind: None,
        lifecycle,
        output: None,
        detail: None,
        has_detail: Some(true),
    };
    let detail = ToolCallDetailResponse {
        message_id,
        key: Some(key.clone()),
        tool_call_id: key.vendor_call_id.clone(),
        lifecycle,
        output: Some("result".into()),
        detail: None,
    };
    let summary = serde_json::to_value(item).unwrap();
    let full = serde_json::to_value(detail).unwrap();
    assert_eq!(summary["key"], full["key"]);
    assert_eq!(summary["lifecycle"], full["lifecycle"]);
    assert!(summary.get("status").is_none());
    let cfg = ts_rs::Config::from_env();
    let summary_binding = TranscriptItem::export_to_string(&cfg).unwrap();
    let detail_binding = ToolCallDetailResponse::export_to_string(&cfg).unwrap();
    for binding in [&summary_binding, &detail_binding] {
        assert!(binding.contains("key: ToolCallKey | null"));
        assert!(binding.contains("lifecycle: ToolLifecycle"));
        assert!(!binding.contains("status: ToolStatus"));
    }
    let event_binding = Event::export_to_string(&cfg).unwrap();
    assert!(event_binding.contains("agent.tool_observed"));
    assert!(event_binding.contains("agent.tool_orphan"));

}

#[test]
fn command_trace_wire_has_one_authority_and_rejects_mixed_evidence() {
    use crossagents_core::exec::{ExecutionId, ExecutionOutcome};
    use crossagents_core::tool_lifecycle::{SessionInstanceId, ToolCallKey, ToolLifecycle};
    use crossagents_core::{AgentId, MessageId};
    use serde_json::json;

    let agent = AgentId::new();
    let execution_id = ExecutionId::new();
    let key = ToolCallKey {
        agent_id: agent,
        session_instance_id: SessionInstanceId::new(),
        message_id: MessageId::new(),
        vendor_call_id: "call".into(),
    };
    let evidence = [
        CommandTraceEvidence::LocalExecutor {
            execution_id,
            outcome: ExecutionOutcome::default(),
        },
        CommandTraceEvidence::VendorTool {
            key: key.clone(),
            lifecycle: ToolLifecycle::Running,
        },
        CommandTraceEvidence::Unknown { checker: false },
    ];
    for evidence in evidence {
        let command = CommandTrace {
            agent,
            command: "echo evidence".into(),
            evidence,
            duration_ms: None,
            at: Utc::now(),
            output_tail: Some("evidence".into()),
        };
        let wire = serde_json::to_value(&command).unwrap();
        assert_eq!(
            serde_json::from_value::<CommandTrace>(wire.clone()).unwrap(),
            command
        );
        let mut old = wire;
        old["execution_id"] = json!(execution_id);
        assert!(serde_json::from_value::<CommandTrace>(old).is_err());
    }
    for invalid in [
        json!({"kind":"local_executor","outcome": ExecutionOutcome::default()}),
        json!({"kind":"vendor_tool","key":key}),
        json!({"kind":"vendor_tool","key":key,"lifecycle":ToolLifecycle::Running,"execution_id":execution_id}),
        json!({"kind":"unknown","checker":true,"outcome": ExecutionOutcome::default()}),
    ] {
        assert!(serde_json::from_value::<CommandTraceEvidence>(invalid).is_err());
    }

    let cfg = ts_rs::Config::from_env();
    let command_binding = CommandTrace::export_to_string(&cfg).unwrap();
    assert!(command_binding.contains("evidence: CommandTraceEvidence"));
    for field in [
        "tool_call_key:",
        "tool_lifecycle:",
        "execution_id:",
        "outcome:",
        "checker:",
    ] {
        assert!(!command_binding.contains(field));
    }
    let evidence_binding = CommandTraceEvidence::export_to_string(&cfg).unwrap();
    for field in [
        "local_executor",
        "vendor_tool",
        "unknown",
        "execution_id: ExecutionId",
        "key: ToolCallKey",
        "lifecycle: ToolLifecycle",
    ] {
        assert!(evidence_binding.contains(field), "missing {field}");
    }
}
