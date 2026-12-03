use chrono::Utc;
use crossagents_core::{RunId, TaskId, TaskReport, TaskStatus};

use super::*;

fn task(key: &str) -> Task {
    Task {
        id: TaskId::new(),
        run_id: RunId::new(),
        key: key.into(),
        title: key.into(),
        spec: crossagents_core::TaskSpec {
            goal: "g".into(),
            ..crossagents_core::TaskSpec::default()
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
        status: TaskStatus::Pending,
        attempts: 0,
        runs: Vec::new(),
        nudges: 0,
        branch: None,
        worktree: None,
        report: TaskReport::default(),
        parent: None,
        progress: None,
        handoffs: Vec::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[test]
fn a_name_is_a_step_when_the_run_has_one() {
    let tasks = vec![task("b"), task("ada")];
    assert_eq!(Target::of("b", &tasks), Some(Target::Step("b".into())));
    // `#` says step, whatever the run has.
    assert_eq!(Target::of("#b", &[]), Some(Target::Step("b".into())));
    assert_eq!(Target::of("#ada", &tasks), Some(Target::Step("ada".into())));
    // The plan's keys win over a teammate of the same name.
    assert_eq!(Target::of("ada", &tasks), Some(Target::Step("ada".into())));
    // Stored routes may only address teammates by immutable id.
    let teammate = crossagents_core::AgentId::new();
    assert_eq!(
        Target::of(&teammate.to_string(), &tasks),
        Some(Target::Teammate(teammate))
    );
    assert_eq!(Target::of("rex", &tasks), None);
    assert_eq!(Target::of("  ", &tasks), None);
    assert_eq!(Target::of("  #  ", &tasks), None);
}

#[test]
fn a_routing_that_is_blank_or_unset_names_nothing() {
    let mut task = task("a");
    assert_eq!(next_of(&task), None);
    assert_eq!(on_reject_of(&task), None);
    task.spec.next = Some("   ".into());
    assert_eq!(next_of(&task), None);
    task.spec.next = Some(" b ".into());
    assert_eq!(next_of(&task), Some("b"));
    task.spec.on_reject = Some(" ada ".into());
    assert_eq!(on_reject_of(&task), Some("ada"));
}

#[test]
fn an_opened_step_gets_a_key_of_its_own() {
    let tasks = vec![task("a"), task("a-next")];
    assert_eq!(free_key(&[], "a-next"), "a-next");
    assert_eq!(free_key(&tasks, "a-next"), "a-next-2");
    let mut tasks = tasks;
    tasks.push(task("a-next-2"));
    assert_eq!(free_key(&tasks, "a-next"), "a-next-3");
}

fn step(
    key: &str,
    stage: Option<u32>,
    next: Option<&str>,
    on_reject: Option<&str>,
) -> PlannedTask {
    PlannedTask {
        key: key.into(),
        title: key.into(),
        spec: crossagents_core::TaskSpec {
            goal: "g".into(),
            stage,
            next: next.map(str::to_owned),
            on_reject: on_reject.map(str::to_owned),
            ..crossagents_core::TaskSpec::default()
        },
        depends_on: Vec::new(),
        assignee: None,
        reviewer: None,
        fresh: true,
        restore: false,
        reviewer_fresh: true,
    }
}

#[test]
fn a_route_that_names_nothing_is_a_problem() {
    let tasks = vec![step("a", None, Some("ghost"), Some("nobody"))];
    let problems = route_problems(&tasks, &[]);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems[0].contains("next names no task and no session \"ghost\""),
        "{problems:?}"
    );
    assert!(
        problems[1].contains("on_reject names no task and no session \"nobody\""),
        "{problems:?}"
    );
    // A session the workspace has is fine, and so is a step of the plan (`#a` too).
    let tasks = vec![
        step("a", None, Some("ada"), None),
        step("b", None, None, Some("#a")),
    ];
    assert!(route_problems(&tasks, &["ada".to_owned()]).is_empty());
}

#[test]
fn a_route_to_the_task_itself_is_a_problem() {
    let tasks = vec![step("a", None, Some("#a"), None)];
    assert_eq!(
        route_problems(&tasks, &[]),
        ["task \"a\": next names the task itself"]
    );
    let tasks = vec![step("a", None, None, Some("a"))];
    assert_eq!(
        route_problems(&tasks, &["a".to_owned()]),
        ["task \"a\": on_reject names the task itself"]
    );
}

#[test]
fn a_next_step_in_an_earlier_stage_is_a_problem() {
    let tasks = vec![
        step("late", Some(2), Some("early"), None),
        step("early", Some(1), None, None),
    ];
    let problems = route_problems(&tasks, &[]);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("next \"early\" is in stage 1"),
        "{problems:?}"
    );
    // Going back to an earlier step is what on_reject is for: no problem there.
    let tasks = vec![
        step("late", Some(2), None, Some("early")),
        step("early", Some(1), None, None),
    ];
    assert!(route_problems(&tasks, &[]).is_empty());
}

#[test]
fn names_are_given_once_each_with_or_without_the_hash() {
    let tasks = vec![
        step("a", None, Some("#b"), Some("ada")),
        step("b", None, Some("ada"), Some("#b")),
    ];
    assert_eq!(route_names(&tasks), ["b", "ada"]);
}
