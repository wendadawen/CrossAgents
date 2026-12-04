use chrono::Utc;
use crossagents_core::{HandoffId, RunId, TaskId, TaskReport, TaskSpec, TaskStatus};

use super::*;

fn task() -> Task {
    let now = Utc::now();
    Task {
        id: TaskId::new(),
        run_id: RunId::new(),
        key: "a".into(),
        title: "task a".into(),
        spec: TaskSpec {
            goal: "do a".into(),
            interfaces: vec!["fn a()".into()],
            ..TaskSpec::default()
        },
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
        runs: Vec::new(),
        nudges: 0,
        branch: None,
        worktree: None,
        report: TaskReport::default(),
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: now,
        updated_at: now,
    }
}

fn agent(name: &str) -> Agent {
    Agent {
        id: AgentId::new(),
        name_source: crossagents_core::NameSource::Chosen,
        topic: None,
        archived_at: None,
        home: std::path::PathBuf::new(),
        name: name.into(),
        plugin: "claude".into(),
        driver: None,
        model: None,
        cwd: ".".into(),
        config: serde_json::Value::Null,
        status: crossagents_core::AgentStatus::Stopped,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[test]
fn roster_lines_say_model_effort_and_whether_it_is_idle() {
    let rex = agent("Rex");
    let mut pal = agent("pal");
    pal.model = Some("haiku".into());
    let mut ada = agent("ada");
    ada.model = Some("gpt-6-luna".into());
    ada.config = serde_json::json!({ "effort": "high" });
    let mut busy = Busy::new();
    busy.insert(ada.id, vec!["a".into(), "b".into()]);
    busy.insert(pal.id, Vec::new());
    let text = roster(
        &[rex.clone(), pal.clone(), ada],
        pal.id,
        &busy,
    );
    assert!(
        text.contains("\n- Rex — claude · idle\n"),
        "{text}"
    );
    assert!(text.contains("\n- pal — haiku · idle (default)\n"), "{text}");
    assert!(
        text.ends_with("\n- ada — gpt-6-luna (effort high) · busy on #a, #b"),
        "{text}"
    );
    // Nothing but the name and the facts: no title, no persona, no display name.
    assert!(!text.contains("builds things"), "{text}");
}

fn card(kind: HandoffKind) -> Handoff {
    Handoff {
        id: HandoffId::new(),
        run_id: RunId::new(),
        task_id: TaskId::new(),
        task_key: "a".into(),
        kind,
        from: None,
        from_name: Some("Rex".into()),
        to: AgentId::new(),
        to_name: "Ada".into(),
        template: None,
        reason: Some("Rex is stuck".into()),
        goal: "do a".into(),
        files: vec!["src/a.rs".into()],
        summary: Some("half done".into()),
        decisions: vec!["fn a()".into(), "keep the old API".into()],
        open_questions: vec!["which way?".into()],
        context_tokens: Some(1200),
        fresh: true,
        outcome: None,
        at: Utc::now(),
    }
}

#[test]
fn kickoff_keeps_request_and_context_boundary() {
    use crossagents_core::{PlanApproval, RunConfig, RunPolicy, RunStatus};
    let now = Utc::now();
    let worker = AgentId::new();
    let mut run = Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        id: RunId::new(),
        title: "title".into(),
        request: "  hello\nworld  ".into(),
        planner: AgentId::new(),
        status: RunStatus::Planning,
        config: RunConfig {
            worker,
            reviewer: None,
            auto_approve: false,
            max_attempts: 1,
            team: vec![],
            policy: RunPolicy::default(),
        },
        repo: "repo".into(),
        base_branch: "main".into(),
        branch: "run".into(),
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: vec![],
        lead_note: None,
        landed: None,
        summary: None,
        checks: vec![],
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
        created_at: now,
        updated_at: now,
    };
    for in_place in [false, true] {
        run.mode = if in_place {
            crossagents_core::RunMode::in_place(crossagents_core::WorkspaceVcs::None)
        } else {
            crossagents_core::RunMode::worktree()
        };
        let text = kickoff(
            &run,
            &[],
            worker,
            &Err("test".into()),
            None,
            "\nsessions: test",
            &Busy::new(),
        );
        assert!(
            text.starts_with("hello\nworld\n\n---\nrun: title (run_id: "),
            "{text}"
        );
        assert!(text.contains("\nsessions: test"));
        // The plan waits for the person: the lead is told to write the tasks and stop,
        // not to do the work itself.
        assert!(
            text.contains("plan_submit") && text.contains("picks who runs each task"),
            "{text}"
        );
        // Under automatic approval nothing is added: the guide already covers it.
        run.config.policy.plan_approval = PlanApproval::Auto;
        let auto = kickoff(
            &run,
            &[],
            worker,
            &Err("test".into()),
            None,
            "",
            &Busy::new(),
        );
        assert!(!auto.contains("plan_submit"), "{auto}");
        run.config.policy.plan_approval = PlanApproval::Required;
    }
    // The dispatch protocol and the roster are fixed sections, in that order, whatever the
    // team is.
    let team = vec![agent("Rex")];
    let text = kickoff(
        &run,
        &team,
        worker,
        &Err("test".into()),
        None,
        "",
        &Busy::new(),
    );
    let dispatch = text
        .find("dispatch: you run the work by delegating")
        .unwrap_or_else(|| panic!("no dispatch protocol:\n{text}"));
    let roster = text
        .find("team (name one as a task's assignee or reviewer)")
        .unwrap_or_else(|| panic!("no roster:\n{text}"));
    assert!(
        dispatch < roster,
        "the roster must follow the protocol:\n{text}"
    );
    assert!(text.contains("\n- Rex — claude · idle"), "{text}");
    // A run with nobody on the team still gets the protocol.
    let alone = kickoff(
        &run,
        &[],
        worker,
        &Err("test".into()),
        None,
        "",
        &Busy::new(),
    );
    assert!(alone.contains("dispatch: you run the work"), "{alone}");
}

#[test]
fn a_new_round_hands_over_four_parts_from_the_records() {
    use crossagents_core::{RunConfig, RunPolicy, RunStatus};
    let now = Utc::now();
    let previous = Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        id: RunId::new(),
        title: "first round".into(),
        request: "first".into(),
        planner: AgentId::new(),
        status: RunStatus::Completed,
        config: RunConfig {
            worker: AgentId::new(),
            reviewer: None,
            auto_approve: false,
            max_attempts: 1,
            team: vec![],
            policy: RunPolicy::default(),
        },
        repo: "repo".into(),
        base_branch: "main".into(),
        branch: "run-first".into(),
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: vec![],
        lead_note: None,
        landed: None,
        summary: Some("Wrote the parser.\nTests pass.".into()),
        checks: vec![],
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: Some(crossagents_core::RunDelivery {
            state: crossagents_core::RunDeliveryState::Pending,
            reference: Some("run-first".into()),
            target: Some("main".into()),
            version: None,
            verification: crossagents_core::RunVerification::Unverified,
        }),
        pending_since: None,
        created_at: now,
        updated_at: now,
    };
    let carry = Carryover {
        previous: previous.clone(),
        constraints: Some("- Keep the public API\n  unchanged.".into()),
        waiting: vec!["Which branch should land?".into()],
    };
    let text = handoff("  Add the printer.  ", &carry);
    assert!(
        text.contains("1. Goal (this round's request, as written):\nAdd the printer."),
        "{text}"
    );
    // Verbatim: the note's own lines and indentation are kept.
    assert!(
        text.contains("2. Constraints in force (team note `constraints`, verbatim):\n- Keep the public API\n  unchanged."),
        "{text}"
    );
    assert!(
        text.contains("3. Previous round result: \"first round\" (run "),
        "{text}"
    );
    assert!(
        text.contains("Completed, not landed; run branch: run-first."),
        "{text}"
    );
    assert!(text.contains("Wrote the parser.\nTests pass."), "{text}");
    assert!(text.contains("4. Open items:"), "{text}");
    assert!(
        text.contains("waiting for the person: Which branch should land?"),
        "{text}"
    );
    assert!(
        text.contains("changes not landed: the previous round's run branch run-first"),
        "{text}"
    );
    assert!(text.contains("note_write, scope team"), "{text}");
    assert!(!text.contains("- none"), "{text}");

    // Nothing carried over: each part still says so.
    let bare = Carryover {
        previous,
        constraints: None,
        waiting: vec![],
    };
    let text = handoff("next", &bare);
    assert!(
        text.contains("none: the team note `constraints` is not set"),
        "{text}"
    );
    assert!(
        text.contains("4. Open items:\n- changes not landed"),
        "{text}"
    );

    // A failed round that did not land may still hold changes on its run branch.
    let mut failed = bare.previous.clone();
    failed.status = RunStatus::Failed;
    let failed = Carryover {
        previous: failed,
        constraints: None,
        waiting: vec![],
    };
    let text = handoff("next", &failed);
    assert!(
        text.contains("changes not landed: the previous round's run branch run-first"),
        "{text}"
    );
}

#[test]
fn a_handover_carries_the_card() {
    let task = task();
    let text = handover(&task, &card(HandoffKind::Reassign));
    assert!(text.starts_with(&assignment(&task)), "{text}");
    for part in [
        "handoff: Rex → Ada (reassigned)",
        "why: Rex is stuck",
        "  - src/a.rs",
        "Their last word: half done",
        "  - keep the old API",
        "  - which way?",
    ] {
        assert!(text.contains(part), "{part} missing:\n{text}");
    }
    // The interfaces are in the assignment once, not again among the decisions.
    assert_eq!(text.matches("fn a()").count(), 1, "{text}");
}

#[test]
fn a_first_assignment_is_the_assignment() {
    let task = task();
    let mut first = card(HandoffKind::Assign);
    first.reason = None;
    assert_eq!(handover(&task, &first), assignment(&task));
}
