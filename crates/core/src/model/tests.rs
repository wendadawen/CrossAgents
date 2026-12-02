use std::path::PathBuf;

use chrono::Utc;

use super::*;
use crate::ids::{AgentId, RunId, TaskId};
use crate::state::TaskStatus;

#[test]
fn a_versioned_workspace_whose_lead_works_in_it_is_the_persons() {
    let mode = RunMode::in_place(WorkspaceVcs::Git);
    assert_eq!(mode.lead, LeadPlace::InPlace);
    assert_eq!(mode.owner, WorkspaceOwner::Person);
}

#[test]
fn a_task_keeps_how_each_of_its_runs_ended() {
    let now = Utc::now();
    let task = Task {
        id: TaskId::new(),
        run_id: RunId::new(),
        key: "a".into(),
        title: "t".into(),
        spec: TaskSpec::default(),
        depends_on: Vec::new(),
        issuer: None,
        assignee: None,
        reviewer: None,
        worker_template: None,
        reviewer_template: None,
        worker_fresh: true,
        worker_restore: false,
        worker_session: None,
        reviewer_session: None,
        model: None,
        effort: None,
        reviewer_fresh: true,
        status: TaskStatus::Running,
        attempts: 1,
        runs: vec![
            TaskRun {
                index: 1,
                started_at: now,
                ended_at: Some(now),
                outcome: TaskRunOutcome::Infrastructure,
                agent: Some(AgentId::new()),
                message: None,
                note: Some("timed out".into()),
                retried: true,
            },
            TaskRun {
                index: 2,
                started_at: now,
                ended_at: None,
                outcome: TaskRunOutcome::Running,
                agent: None,
                message: None,
                note: None,
                retried: false,
            },
        ],
        nudges: 0,
        branch: None,
        worktree: None,
        report: TaskReport::default(),
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    let json = serde_json::to_value(&task).unwrap();
    assert_eq!(json["runs"][0]["outcome"], "infrastructure");
    assert_eq!(json["runs"][0]["retried"], true);
    assert_eq!(
        serde_json::from_value::<Task>(json).unwrap().runs,
        task.runs
    );
}

#[test]
fn identity_names_the_agent_and_its_model() {
    let now = Utc::now();
    let agent = Agent {
        id: AgentId::new(),
        name: "Luna".into(),
        name_source: NameSource::Generated,
        plugin: "codex".into(),
        driver: None,
        model: Some("gpt-6-luna".into()),
        home: PathBuf::from("."),
        cwd: PathBuf::from("."),
        config: serde_json::Value::Null,
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        topic: Some("写个冒泡排序".into()),
        archived_at: None,
    };
    let text = agent.identity();
    assert!(
        text.starts_with("You are Luna, an agent in CrossAgents running on gpt-6-luna (codex)."),
        "{text}"
    );
    assert!(
        !text.contains("写个冒泡排序"),
        "the title is not the name: {text}"
    );
}

#[test]
fn accepts_valid_names() {
    for name in [
        "a",
        "alice",
        "Luna",
        "Nova 2",
        "worker-1",
        "plan_2",
        "émile",
        "a.b",
        "露娜",
        &"z".repeat(32),
    ] {
        assert!(validate_agent_name(name).is_ok(), "{name}");
    }
}

#[test]
fn rejects_invalid_names() {
    for name in [
        "",
        "1worker",
        "-x",
        " x",
        "x ",
        "a  b",
        "a/b",
        "01a163ee-3727-75d0-ab0f-e2fb5e88ffdf",
        // 32 hex digits read as an id too.
        &"a".repeat(32),
        &"z".repeat(33),
    ] {
        assert!(validate_agent_name(name).is_err(), "{name}");
    }
}

#[test]
fn task_spec_fills_defaults() {
    let spec: TaskSpec = serde_json::from_str(r#"{"goal":"do it"}"#).unwrap();
    assert_eq!(spec.goal, "do it");
    assert!(spec.acceptance.is_empty() && spec.scope.allow.is_empty());
}

#[test]
fn continuation_state_recorded_before_notices_loads_as_not_notified() {
    let now = Utc::now();
    let old = serde_json::json!({
        "owner": AgentId::new(), "phase": "exhausted", "next_step": "a person must look",
        "attempts": 3, "next_at": null, "last_attempt_at": now, "delivery_error": null,
    });
    let state: ContinuationState = serde_json::from_value(old).unwrap();
    assert!(!state.exhausted_notified);
    assert!(!state.delivery_error_notified);
}
