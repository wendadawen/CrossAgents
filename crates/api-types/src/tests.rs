use chrono::Utc;
use ts_rs::TS;

use super::*;

#[test]
fn agent_roster_preserves_optional_unusable_reason() {
    let now = chrono::Utc::now();
    let agent = Agent {
        id: crossagents_core::AgentId::new(),
        name: "Cursor".into(),
        name_source: Default::default(),
        plugin: "cursor".into(),
        driver: None,
        model: None,
        home: Default::default(),
        cwd: Default::default(),
        config: serde_json::json!({}),
        status: crossagents_core::AgentStatus::Idle,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: None,
    };
    let response = ListAgentsResponse {
        agents: vec![agent.clone(), agent],
        domains: vec![crossagents_core::SessionDomain::Solo, crossagents_core::SessionDomain::Team],
        team_work_ids: vec![None, None],
        last_activity_at: vec![Some(now), None],
        unusable: vec![Some("unavailable".into()), None],
        unguarded: vec![true, false],
        cursor_mcp: vec![Some(CursorMcpStatus::HeadlessHistory), None],
        delivery: vec![crossagents_core::DeliveryStatus { state: crossagents_core::DeliveryState::Turn, queued: 2 }, Default::default()],
        now: vec![
            Some(crossagents_core::AgentNow {
                kind: crossagents_core::NowKind::Reviewing,
                run_id: crossagents_core::RunId::new(),
                run_title: "Login".into(),
                task_key: Some("auth".into()),
            }),
            None,
        ],
    };
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["agents"][0]["unusable"], "unavailable");
    assert_eq!(value["agents"][0]["last_activity_at"], serde_json::to_value(now).unwrap());
    assert!(value["agents"][1]["last_activity_at"].is_null());
    assert_eq!(value["agents"][0]["cursor_mcp"], "headless_history");
    assert!(value["agents"][1].get("cursor_mcp").is_none());
    assert!(value["agents"][1].get("unusable").is_none());
    assert_eq!(value["agents"][0]["now"]["kind"], "reviewing");
    assert_eq!(value["agents"][0]["now"]["task_key"], "auth");
    assert!(value["agents"][1]["now"].is_null());
    let restored: ListAgentsResponse = serde_json::from_value(value).unwrap();
    assert_eq!(restored, response);
}

#[test]
fn agent_roster_wire_format_is_the_agent_plus_extras() {
    let now = chrono::Utc::now();
    let agent = Agent {
        id: crossagents_core::AgentId::new(),
        name: "Cursor".into(),
        name_source: Default::default(),
        plugin: "cursor".into(),
        driver: None,
        model: None,
        home: Default::default(),
        cwd: Default::default(),
        config: serde_json::json!({}),
        status: crossagents_core::AgentStatus::Idle,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: None,
    };
    let response = ListAgentsResponse {
        agents: vec![agent.clone(), agent.clone()],
        domains: vec![crossagents_core::SessionDomain::Solo, crossagents_core::SessionDomain::Team],
        team_work_ids: vec![None, None],
        last_activity_at: vec![Some(now), None],
        unusable: vec![Some("unavailable".into())],
        unguarded: vec![true],
        cursor_mcp: vec![Some(CursorMcpStatus::AcpEligible)],
        delivery: vec![Default::default()],
        now: Vec::new(),
    };
    let mut first = serde_json::to_value(&agent).unwrap();
    first["session_domain"] = "solo".into();
    first["team_work_id"] = serde_json::Value::Null;
    first["last_activity_at"] = serde_json::to_value(now).unwrap();
    first["unusable"] = "unavailable".into();
    first["unguarded"] = true.into();
    first["cursor_mcp"] = "acp_eligible".into();
    first["delivery"] = serde_json::json!({"state":"idle","queued":0});
    first["now"] = serde_json::Value::Null;
    let mut second = serde_json::to_value(&agent).unwrap();
    second["session_domain"] = "team".into();
    second["team_work_id"] = serde_json::Value::Null;
    second["last_activity_at"] = serde_json::Value::Null;
    second["unguarded"] = false.into();
    second["delivery"] = serde_json::json!({"state":"idle","queued":0});
    second["now"] = serde_json::Value::Null;
    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        serde_json::json!({ "agents": [first, second] })
    );
}

#[test]
fn agent_roster_binding_uses_the_cursor_mcp_status_enum() {
    let cfg = ts_rs::Config::from_env();
    let roster = ListAgentsResponse::export_to_string(&cfg).unwrap();
    assert!(
        roster.contains("cursor_mcp?: import('./CursorMcpStatus').CursorMcpStatus,"),
        "unexpected roster binding: {roster}"
    );

    let wire = serde_json::to_string(&CursorMcpStatus::InvalidAcpId).unwrap();
    assert_eq!(wire, "\"invalid_acp_id\"");
    let status = CursorMcpStatus::export_to_string(&cfg).unwrap();
    assert!(
        status.contains(wire.as_str()),
        "unexpected status binding: {status}"
    );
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
    assert_eq!(json["api"], "v3");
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
