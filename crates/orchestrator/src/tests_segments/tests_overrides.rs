use crossagents_core::{
    AgentId, ClaimRole, CoreError, Run, RunId, RunStatus, SegmentSession, TaskSpec, TaskStatus,
};
use serde_json::json;

use crate::engine::{Approval, TaskOverride};

use super::tests_helpers::{Fixture, Move, agent, planned};

// ---------------------------------------------------------------------------------------
// The person's pick at approval applies to the segment only

fn approval_plan(f: &Fixture) -> Vec<crossagents_core::PlannedTask> {
    let task = |key: &str, assignee: AgentId| crossagents_core::PlannedTask {
        key: key.into(),
        title: format!("task {key}"),
        spec: TaskSpec {
            goal: format!("do {key}"),
            scope: crossagents_core::Scope {
                allow: vec![format!("{key}/")],
                ..Default::default()
            },
            ..TaskSpec::default()
        },
        depends_on: Vec::new(),
        assignee: Some(assignee),
        reviewer: None,
        fresh: true,
        restore: false,
        reviewer_fresh: true,
    };
    vec![task("a", f.rex.id), task("b", f.max.id)]
}

async fn awaiting_approval(f: &Fixture) -> Run {
    let mut run = f.store.get_run(f.run.id).await.unwrap();
    run.status = RunStatus::AwaitingApproval;
    run.plan = approval_plan(f);
    f.store.update_run(&run).await.unwrap();
    run
}

#[tokio::test]
async fn approval_describes_planned_choices_and_dispatch_reports_the_actual_workers() {
    let f = Fixture::new().await;
    let mut run = awaiting_approval(&f).await;
    run.plan[0].assignee = None;
    let mut waiting = run.plan[1].clone();
    waiting.key = "c".into();
    waiting.depends_on = vec!["a".into()];
    waiting.assignee = Some(f.ivy.id);
    run.plan.push(waiting);
    f.store.update_run(&run).await.unwrap();

    let approved = f
        .orchestrator
        .approve(
            run.id,
            Approval {
                assignees: vec![("b".into(), None)],
                ..Approval::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(approved.plan[0].assignee, None);
    assert_eq!(approved.plan[1].assignee, None);
    assert_eq!(approved.plan[2].assignee, Some(f.ivy.id));

    let notices = f.host.notices.lock().await.clone();
    let approval = notices.iter().find(|n| n.contains("was approved")).unwrap();
    assert!(
        approval.contains("#a 待自动分配") && approval.contains("#b 待自动分配"),
        "{approval}"
    );
    assert!(approval.contains("#c 指定 Ivy"), "{approval}");
    assert!(
        !approval.contains("交给") && !approval.contains("the default worker"),
        "{approval}"
    );
    let a = f.task_by_key("a").await;
    let b = f.task_by_key("b").await;
    for task in [&a, &b] {
        assert_eq!(task.status, TaskStatus::Running);
        let actual = f.store.get_agent(task.assignee.unwrap()).await.unwrap();
        let expected = format!("#{} 交给 {}（", task.key, actual.name);
        assert!(
            notices.iter().any(|n| n.starts_with(expected.as_str())),
            "{notices:?}"
        );
    }
    assert_ne!(a.assignee, b.assignee);
    let c = f.task_by_key("c").await;
    assert_eq!((c.status, c.assignee), (TaskStatus::Pending, None));
    assert!(
        !notices.iter().any(|n| n.starts_with("#c 交给")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_model_and_effort_picked_at_approval_apply_to_that_task_only() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    let before = f.agents().await;

    f.orchestrator
        .approve(
            f.run.id,
            Approval {
                overrides: vec![(
                    "a".into(),
                    TaskOverride {
                        model: Some("big-model".into()),
                        effort: Some("High".into()),
                    },
                )],
                ..Approval::default()
            },
        )
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Written on the task, not on any agent; nobody was created for the pick.
    assert_eq!(f.agents().await, before);
    let a = f.task_by_key("a").await;
    assert_eq!(
        (a.model.as_deref(), a.effort.as_deref()),
        (Some("big-model"), Some("high"))
    );
    let b = f.task_by_key("b").await;
    assert_eq!((b.model, b.effort), (None, None));
    // Rex's segment runs on the pick; Max's on its own.
    let segments = f.host.segments().await;
    let rex = segments.iter().find(|(who, ..)| *who == f.rex.id).unwrap();
    assert_eq!(
        (rex.2.model.as_deref(), rex.2.effort.as_deref()),
        (Some("big-model"), Some("high"))
    );
    let max = segments.iter().find(|(who, ..)| *who == f.max.id).unwrap();
    assert_eq!((max.2.model.clone(), max.2.effort.clone()), (None, None));
    // The lead hears it as a change of the person's.
    let told = f.host.notices.lock().await.join("\n");
    assert!(
        told.contains("#a runs on model big-model and reasoning effort high for this task only"),
        "{told}"
    );
    // The teammate's own setting is untouched on the record: the pick is the segment's.
    let rex = f.store.get_agent(f.rex.id).await.unwrap();
    assert_eq!(rex.model.as_deref(), Some("own-model"));
}

#[tokio::test]
async fn the_pick_of_a_task_does_not_follow_it_to_another_teammate() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    f.orchestrator
        .approve(
            f.run.id,
            Approval {
                overrides: vec![(
                    "a".into(),
                    TaskOverride {
                        model: Some("big-model".into()),
                        effort: None,
                    },
                )],
                ..Approval::default()
            },
        )
        .await
        .unwrap();
    f.orchestrator
        .task_assign(&f.lead, json!({ "task": "b", "to": f.rex.id }))
        .await
        .ok();
    // a goes to Ivy (the reviewer is a teammate too): the pick was for Rex.
    f.orchestrator
        .task_assign(&f.lead, json!({ "task": "a", "to": f.ivy.id }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    let a = f.task_by_key("a").await;
    assert_eq!((a.model.clone(), a.assignee), (None, Some(f.ivy.id)));
    let segments = f.host.segments().await;
    let ivy = segments.iter().find(|(who, ..)| *who == f.ivy.id).unwrap();
    assert_eq!(ivy.2.model, None);
}

#[tokio::test]
async fn approving_with_someone_outside_the_team_is_refused_and_nobody_is_created() {
    let f = Fixture::new().await;
    awaiting_approval(&f).await;
    let stranger = agent("Zed", &f.run.repo);
    f.store.insert_agent(&stranger).await.unwrap();
    let before = f.agents().await;

    let err = f
        .orchestrator
        .approve(
            f.run.id,
            Approval {
                assignees: vec![("a".into(), Some(stranger.id))],
                ..Approval::default()
            },
        )
        .await
        .unwrap_err();

    assert!(err.to_string().contains("not on this run's team"), "{err}");
    assert_eq!(f.agents().await, before);
    assert_eq!(
        f.store.get_run(f.run.id).await.unwrap().status,
        RunStatus::AwaitingApproval
    );
}

// ---------------------------------------------------------------------------------------
// Quota: another login of the vendor, else another teammate, else the task waits

#[tokio::test]
async fn a_spent_account_gives_the_segment_another_login_of_the_same_vendor() {
    let f = Fixture::new().await;
    f.host.route_to(crossagents_core::model::Route::Account {
        account: "second".into(),
        reason: "runs on account second instead: account first is spent".into(),
    });
    let before = f.agents().await;

    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    // Rex itself, on the other account for this segment: nobody is cloned.
    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.rex.id), "{task:?}");
    let segments = f.host.segments().await;
    assert_eq!(segments[0].2.account.as_deref(), Some("second"));
    assert_eq!(segments[0].2.session, SegmentSession::New);
    assert!(
        task.progress
            .as_deref()
            .is_some_and(|p| p.contains("account second")),
        "{task:?}"
    );
}

#[tokio::test]
async fn with_no_account_left_the_task_goes_to_another_teammate_with_a_card() {
    let f = Fixture::new().await;
    f.host.route_to(crossagents_core::model::Route::Teammate {
        agent: f.max.id,
        reason: "given to Max instead: Rex's account is out of quota".into(),
    });
    let before = f.agents().await;

    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.max.id), "{task:?}");
    assert_eq!(
        task.worker_template,
        Some(f.max.id),
        "the scheduler counts Max as occupied"
    );
    let card = task.handoffs.last().unwrap();
    assert_eq!((card.to, card.template.as_deref()), (f.max.id, Some("Rex")));
    assert!(
        card.reason
            .as_deref()
            .is_some_and(|r| r.contains("given to Max")),
        "{card:?}"
    );
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let told = f.host.notices.lock().await.join("\n");
    assert!(
        told.contains("#a 交给 Max") && told.contains("原定 Rex"),
        "{told}"
    );
}

#[tokio::test]
async fn with_nothing_left_anywhere_the_task_waits_and_says_why() {
    let f = Fixture::new().await;
    f.host.route_to(crossagents_core::model::Route::Exhausted {
        reason: "account first is spent; no other account or teammate has quota left".into(),
    });
    let before = f.agents().await;

    let out = f.create(json!([planned("a", f.rex.id, &["a/"])])).await;

    assert_eq!(f.agents().await, before);
    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Pending, "{task:?}");
    assert!(
        task.progress.as_deref().is_some_and(
            |p| p.starts_with("not started: ") && p.contains("no other account or teammate")
        ),
        "{task:?}"
    );
    assert_eq!(
        out["not_started"].as_array().map(Vec::len),
        Some(1),
        "{out}"
    );
    assert!(f.host.segments().await.is_empty());
    assert!(
        f.claim_of(f.rex.id).await.is_none(),
        "nothing is held for a task that waits"
    );
}

#[tokio::test]
async fn a_worker_that_hits_its_limit_goes_on_in_a_new_session_on_the_other_account() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    f.host.route_to(crossagents_core::model::Route::Account {
        account: "second".into(),
        reason: "runs on account second instead: account first hit its limit".into(),
    });
    let before = f.agents().await;

    f.orchestrator
        .rate_limited(f.rex.id, "5h window")
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Rex went home and came back for the same task in a new session on the other account.
    assert_eq!(f.agents().await, before);
    let after = f.task_by_key("a").await;
    assert_eq!(
        (after.assignee, after.status),
        (Some(f.rex.id), TaskStatus::Running),
        "{after:?}"
    );
    assert!(after.worker_session.is_none(), "a new session: {after:?}");
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 2, "{segments:?}");
    assert_eq!(segments[1].1, task.worktree.clone().unwrap());
    assert_eq!(segments[1].2.account.as_deref(), Some("second"));
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        after.handoffs.last().unwrap().kind,
        crossagents_core::HandoffKind::Reroute
    );
}

#[tokio::test]
async fn a_lead_that_cannot_move_opens_a_new_session_in_the_run_checkout_and_goes_home() {
    let f = Fixture::new().await;
    f.host
        .pinned
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // A planner with a conversation of its own (not a new one): Max, free.
    let dir = f.orchestrator.integration_path(&f.run);
    let (lead, copied) = f
        .orchestrator
        .lead_in(&f.max, f.run.id, &dir)
        .await
        .expect("the lead opens a segment instead of waiting");
    assert!(!copied, "no copy of it is made");
    assert_eq!(lead.id, f.max.id);
    assert_eq!(f.agents().await, 4, "no agent was added");
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].0, f.max.id);
    assert_eq!(segments[0].1, dir);
    assert_eq!(segments[0].2.session, SegmentSession::New);
    let claim = f.claim_of(f.max.id).await.expect("held for the run");
    assert_eq!(claim.run_id, f.run.id);
    assert_eq!(claim.role, ClaimRole::Lead);
    assert!(!claim.fresh);
    // The run lets go: back to its own conversation.
    f.orchestrator.let_go(f.run.id, f.max.id).await.unwrap();
    assert!(f.claim_of(f.max.id).await.is_none());
    assert_eq!(
        f.host.moves.lock().await.last(),
        Some(&Move::Home(f.max.id))
    );
    let record = f.store.get_agent(f.max.id).await.unwrap();
    assert_eq!(record.cwd, record.home());
}

#[tokio::test]
async fn a_lead_that_cannot_move_and_is_held_elsewhere_is_busy() {
    let f = Fixture::new().await;
    f.host
        .pinned
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let dir = f.orchestrator.integration_path(&f.run);
    f.orchestrator
        .claim(&f.max, f.run.id, None, ClaimRole::Lead, false)
        .await
        .unwrap();
    let err = f
        .orchestrator
        .lead_in(&f.max, RunId::new(), &dir)
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Busy(_)), "{err:?}");
}

#[tokio::test]
async fn quota_routing_cannot_seat_a_removed_teammate() {
    let f = Fixture::new().await;
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.retain(|id| *id != f.max.id);
    f.store.update_work(&work).await.unwrap();
    f.host.route_to(crossagents_core::model::Route::Teammate {
        agent: f.max.id,
        reason: "quota decision from an obsolete roster".into(),
    });
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    let task = f.task_by_key("a").await;
    assert_eq!((task.status, task.assignee, task.worker_template),
        (TaskStatus::Pending, None, Some(f.rex.id)));
    assert!(f.claim_of(f.max.id).await.is_none());
    assert!(f.host.segments().await.is_empty());
    assert!(task.handoffs.is_empty());
}
