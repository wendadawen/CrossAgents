use crossagents_core::{
    AgentClaim, ClaimRole, EventKind, Run, RunId, RunStatus, SegmentSession, TaskStatus,
};
use serde_json::json;

use super::tests_helpers::{Fixture, Move, agent, planned, spec};

// ---------------------------------------------------------------------------------------
// Dispatch: the teammate itself, in a new session, in the task's worktree

#[tokio::test]
async fn a_task_goes_to_the_teammate_itself_in_a_new_session_in_its_worktree() {
    let f = Fixture::new().await;
    let before = f.agents().await;

    let out = f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;

    assert_eq!(out["not_started"], json!([]), "{out}");
    // Nobody was created or cloned: the teammate has the task.
    assert_eq!(f.agents().await, before);
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Running, "{task:?}");
    assert_eq!(task.assignee, Some(f.rex.id), "{task:?}");
    // It moved into the task's worktree, in a new CLI session (a clean context).
    let worktree = task.worktree.clone().expect("a worktree");
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    let (who, dir, plan) = &segments[0];
    assert_eq!(*who, f.rex.id);
    assert_eq!(*dir, worktree);
    assert_eq!(plan.session, SegmentSession::New);
    assert_eq!(plan.model, None, "no pick of the person: its own model");
    assert_eq!(
        f.store
            .get_agent(f.rex.id)
            .await
            .unwrap()
            .cwd,
        worktree
    );
    // Held for the task, as itself: not an execution session, so it is let go home.
    let claim = f.claim_of(f.rex.id).await.expect("held");
    assert_eq!(
        (claim.role, claim.task_id, claim.fresh),
        (ClaimRole::Worker, Some(task.id), false)
    );
    // The card names the teammate by its own name: that is where messages for it go.
    let card = task.handoffs.last().expect("a card");
    assert_eq!(
        (card.to, card.to_name.as_str(), card.fresh),
        (f.rex.id, "Rex", true)
    );
    assert!(card.template.is_none(), "{card:?}");
    let told = f.host.notices.lock().await.clone();
    assert!(
        told.iter().any(|n| n.contains("#a 交给 Rex")),
        "the lead is told who has it: {told:?}"
    );
    assert!(
        !told.iter().any(|n| n.contains("模板") || n.contains("w-")),
        "{told:?}"
    );
    // The segment began in its own event stream.
    let begun = f.events().await.into_iter().any(|e| {
        matches!(&e, EventKind::AgentSegmentStarted { id, key, role, .. }
            if *id == f.rex.id && key == "a" && *role == ClaimRole::Worker)
    });
    assert!(begun, "an agent.segment_started for Rex");
    // The opening message reached Rex itself.
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("do a")),
        "{:?}",
        f.host.sent.lock().await
    );
}

#[tokio::test]
async fn the_session_of_a_segment_is_written_on_the_task_and_rework_rejoins_it() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    let worktree = task.worktree.clone().unwrap();

    // The CLI session the segment runs in starts: it is the task's.
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    let task = f.task_by_key("a").await;
    assert_eq!(
        task.worker_session.as_deref(),
        Some("session-a"),
        "{task:?}"
    );

    // The teammate reports, and the lead sends it back after something moved it away.
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    f.until("a", TaskStatus::Passed).await;
    f.store
        .update_agent_cwd(f.rex.id, &f.run.repo)
        .await
        .unwrap();
    f.host.moves.lock().await.clear();
    f.store
        .append_event(EventKind::AgentSessionStarted {
            id: f.rex.id,
            session_id: "somewhere-else".into(),
        })
        .await
        .unwrap();
    let before = f.agents().await;

    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "once more" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    // Rework went to Rex, after it was put back in the worktree with the task's session id.
    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    assert_eq!(segments[0].0, f.rex.id);
    assert_eq!(segments[0].1, worktree);
    assert_eq!(
        segments[0].2.session,
        SegmentSession::Resume("session-a".into())
    );
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("once more")),
        "the rework reaches the teammate itself"
    );
    assert_eq!(f.agents().await, before, "nobody was cloned for the rework");
}

#[tokio::test]
async fn a_rework_that_finds_the_teammate_where_it_was_moves_nothing() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;
    // The store says the same: its last session is the task's.
    f.store
        .append_event(EventKind::AgentSessionStarted {
            id: f.rex.id,
            session_id: "session-a".into(),
        })
        .await
        .unwrap();
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    f.until("a", TaskStatus::Passed).await;
    f.host.moves.lock().await.clear();

    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "again" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    assert!(f.host.moves.lock().await.is_empty(), "it is there already");
    assert!(
        f.host
            .sent_to(f.rex.id)
            .await
            .iter()
            .any(|t| t.contains("again"))
    );
}

// ---------------------------------------------------------------------------------------
// One task at a time: a busy teammate makes the next task wait

#[tokio::test]
async fn a_second_task_for_a_busy_teammate_waits_until_it_is_free() {
    let f = Fixture::new().await;
    f.create(json!([
        planned("a", f.rex.id, &["a/"]),
        planned("b", f.rex.id, &["b/"])
    ]))
    .await;
    f.orchestrator.drain_relays().await;

    let a = f.task_by_key("a").await;
    let b = f.task_by_key("b").await;
    assert_eq!(a.status, TaskStatus::Running, "{a:?}");
    assert_eq!(b.status, TaskStatus::Pending, "b waits for Rex: {b:?}");
    assert_eq!(f.host.segments().await.len(), 1);

    // Another teammate is free: its task starts at once.
    f.create(json!([planned("c", f.max.id, &["c/"])])).await;
    assert_eq!(f.task_by_key("c").await.status, TaskStatus::Running);

    // Rex's task ends (cancelled by the lead): it goes home, and b starts with it.
    f.orchestrator
        .task_cancel(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;
    let moves = f.host.moves.lock().await.clone();
    let home = moves
        .iter()
        .position(|m| *m == Move::Home(f.rex.id))
        .expect("Rex went home");
    let again = moves
        .iter()
        .rposition(|m| matches!(m, Move::Segment(who, _, _) if *who == f.rex.id))
        .expect("and began another segment");
    assert!(home < again, "home first, then the next task: {moves:?}");
    let b = f.task_by_key("b").await;
    assert_eq!(b.status, TaskStatus::Running, "{b:?}");
    assert_eq!(b.assignee, Some(f.rex.id));
    // Its own new session in its own worktree.
    assert_ne!(b.worktree, f.task_by_key("a").await.worktree);
    let segments = f.host.segments().await;
    let last = segments.last().unwrap();
    assert_eq!(
        (last.0, last.2.session.clone()),
        (f.rex.id, SegmentSession::New)
    );
}

#[tokio::test]
async fn a_task_whose_teammate_is_held_elsewhere_stays_pending_and_says_why() {
    let f = Fixture::new().await;
    // Max is held by something else (another run, say): the scheduler does not know.
    let other = Run {
        id: RunId::new(),
        status: RunStatus::Completed,
        ..f.run.clone()
    };
    f.store.insert_run(&other).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            f.max.id,
            other.id,
            None,
            ClaimRole::Lead,
            false,
        ))
        .await
        .unwrap();

    let out = f.create(json!([planned("a", f.max.id, &["a/"])])).await;

    let task = f.task_by_key("a").await;
    assert_eq!(task.status, TaskStatus::Pending, "{task:?}");
    assert!(
        task.progress
            .as_deref()
            .is_some_and(|p| p.starts_with("not started: ") && p.contains("Max")),
        "{task:?}"
    );
    assert_eq!(
        out["not_started"].as_array().map(Vec::len),
        Some(1),
        "{out}"
    );
    assert!(f.host.segments().await.is_empty());
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_automatic_task_that_cannot_start_remains_available_for_automatic_assignment() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])]))
        .await;
    let other = Run {
        id: RunId::new(),
        status: RunStatus::Completed,
        ..f.run.clone()
    };
    f.store.insert_run(&other).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            f.max.id,
            other.id,
            None,
            ClaimRole::Lead,
            false,
        ))
        .await
        .unwrap();

    f.create(json!([{"key": "b", "title": "b", "spec": spec("do b", &["b/"])}]))
        .await;
    let b = f.task_by_key("b").await;
    assert_eq!(
        (b.status, b.assignee, b.worker_template),
        (TaskStatus::Pending, None, None)
    );
    assert!(
        !f.host.notices.lock().await.iter().any(|n| n.starts_with("#b 交给"))
    );

    // Rex becomes free, so the next automatic choice need not wait for Max.
    f.orchestrator
        .task_cancel(&f.lead, json!({"task": "a"}))
        .await
        .unwrap();
    let b = f.task_by_key("b").await;
    assert_eq!((b.status, b.assignee), (TaskStatus::Running, Some(f.rex.id)));
    assert!(
        f.host.notices.lock().await.iter().any(|n| n.starts_with("#b 交给 Rex"))
    );
}

// ---------------------------------------------------------------------------------------
// The review is a segment of the reviewer, not a clone

#[tokio::test]
async fn a_review_is_done_by_the_reviewer_itself_in_a_new_session() {
    let f = Fixture::new().await;
    f.create(json!([json!({
        "key": "a", "title": "task a", "assignee": f.rex.id, "reviewer": f.ivy.id,
        "spec": spec("do a", &["a/"]),
    })]))
    .await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    let before = f.agents().await;

    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    let task = f.until("a", TaskStatus::Reviewing).await;
    f.orchestrator.drain_relays().await;
    assert_eq!(task.reviewer, Some(f.ivy.id), "{task:?}");
    assert_eq!(f.agents().await, before, "no reviewer was cloned");
    assert_eq!(f.host.clones.load(std::sync::atomic::Ordering::SeqCst), 0);
    let ivy = f
        .host
        .segments()
        .await
        .into_iter()
        .find(|(who, ..)| *who == f.ivy.id);
    let (_, dir, plan) = ivy.expect("Ivy moved into an independent review checkout");
    assert_ne!(Some(&dir), task.worktree.as_ref());
    assert_eq!(Some(dir), task.report.review_workspace);
    assert_eq!(plan.session, SegmentSession::New);
    let claim = f.claim_of(f.ivy.id).await.expect("held");
    assert_eq!((claim.role, claim.fresh), (ClaimRole::Reviewer, false));
    assert!(
        f.host
            .sent_to(f.ivy.id)
            .await
            .iter()
            .any(|t| t.contains("Review branch"))
    );
    // The worker stays on its task while it is reviewed: it answers the review itself.
    assert_eq!(
        f.claim_of(f.rex.id).await.map(|c| c.role),
        Some(ClaimRole::Worker)
    );

    // The reviewer's session is the review's.
    f.orchestrator
        .note_session(f.ivy.id, "review-session".into())
        .await;
    assert_eq!(
        f.task_by_key("a").await.reviewer_session.as_deref(),
        Some("review-session")
    );
}

#[tokio::test]
async fn a_reviewer_without_a_verdict_is_reminded_once() {
    let f = Fixture::with_git().await;
    f.claim_lead().await;
    f.create(json!([{
        "key": "a", "title": "a", "assignee": f.rex.id, "reviewer": f.ivy.id,
        "spec": spec("do a", &["a/"])
    }]))
    .await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();
    let task = f.until("a", TaskStatus::Reviewing).await;
    drop(f.orchestrator.lock(f.run.id).await);
    f.orchestrator.drain_relays().await;
    let reviewer = f.ivy.id;
    let issuer = f.lead.id;
    assert_eq!(task.reviewer, Some(reviewer));
    assert_eq!(task.report.review_attempt, 1);
    let sha = task.report.reviewed_sha.as_deref().unwrap();

    // The first empty turn: reminded, the lead does not hear of it.
    let sent = f.host.sent.lock().await.len();
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    f.orchestrator.drain_relays().await;
    {
        let messages = f.host.sent.lock().await;
        assert_eq!(messages.len(), sent + 1);
        let last = messages.last().unwrap();
        assert_eq!(last.0, reviewer);
        assert!(
            last.1.contains("review_submit")
                && last.1.contains("cannot wake a turn")
                && last.1.contains(&format!("reviewed_sha: {sha}"))
                && last.1.contains("review_attempt: 1"),
            "{}", last.1
        );
    }
    // The second: the lead is told (no second reminder).
    let sent = f.host.sent.lock().await.len();
    assert!(
        !f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    f.orchestrator.drain_relays().await;
    assert_eq!(f.host.sent.lock().await.len(), sent);

    // A new, durably opened review round gets its own reminder.
    f.orchestrator.interrupt_execution(reviewer).await.unwrap();
    f.orchestrator
        .review_request(&f.lead, json!({"task": "a"}))
        .await
        .unwrap();
    let task = f.until("a", TaskStatus::Reviewing).await;
    f.orchestrator.drain_relays().await;
    assert_eq!(task.report.review_attempt, 2);
    let sent = f.host.sent.lock().await.len();
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, false)
            .await
    );
    f.orchestrator.drain_relays().await;
    {
        let messages = f.host.sent.lock().await;
        assert_eq!(messages.len(), sent + 1);
        let last = messages.last().unwrap();
        assert_eq!(last.0, reviewer);
        assert!(last.1.contains("review_attempt: 2"), "{}", last.1);
    }
    // A cancelled turn: quiet only when a message waits for the reviewer.
    assert!(
        !f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, true)
            .await
    );
    f.host.queued.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        f.orchestrator
            .review_turn_ended(&task, reviewer, issuer, true)
            .await
    );
    assert_eq!(f.host.sent.lock().await.len(), sent + 1);
}

#[tokio::test]
async fn a_review_waits_for_a_reviewer_that_is_busy_and_opens_when_it_is_free() {
    let f = Fixture::with_git().await;
    f.create(json!([
        {
            "key": "b", "title": "task b", "assignee": f.max.id, "reviewer": f.ivy.id,
            "spec": spec("do b", &["b/"]),
        },
        {
            "key": "a", "title": "task a", "assignee": f.rex.id, "reviewer": f.ivy.id,
            "spec": spec("do a", &["a/"]),
        }
    ]))
    .await;

    // Ivy is already reviewing another task, in its own checkout with a live claim.
    let other = f.task_by_key("b").await;
    f.orchestrator
        .complete(&f.max, other.id, "done".into())
        .await
        .unwrap();
    let other = f.until("b", TaskStatus::Reviewing).await;
    let held = f.claim_of(f.ivy.id).await.expect("Ivy holds the first review");
    assert_eq!(
        (held.task_id, held.role),
        (Some(other.id), ClaimRole::Reviewer)
    );
    let other_checkout = other.report.review_workspace.as_ref().unwrap();
    assert!(other_checkout.is_dir());

    let task = f.task_by_key("a").await;
    f.orchestrator
        .complete(&f.rex, task.id, "done".into())
        .await
        .unwrap();

    f.until("a", TaskStatus::Passed).await;
    // Verification publishes Passed before it attempts to open the review, while
    // still holding the run lock. Read the task again after that attempt finishes.
    let waiting = {
        let _guard = f.orchestrator.lock(f.run.id).await;
        f.task_by_key("a").await
    };
    assert_eq!(waiting.status, TaskStatus::Passed);
    assert!(
        waiting
            .progress
            .as_deref()
            .is_some_and(|p| {
                p.starts_with("review waits: ") && p.contains("Ivy is busy") && p.contains("#b")
            }),
        "{waiting:?}"
    );
    assert_eq!(f.claim_of(f.ivy.id).await, Some(held));
    assert!(waiting.reviewer.is_none());
    assert!(waiting.report.review_workspace.is_none());
    assert_eq!(waiting.report.review_attempt, 0);
    assert!(other_checkout.is_dir());
    assert_eq!(
        f.store.get_agent(f.ivy.id).await.unwrap().cwd,
        *other_checkout
    );
    f.orchestrator.drain_relays().await;

    // Ivy submits the first verdict through its actual review claim and becomes free.
    f.orchestrator
        .admit_tool(&f.ivy, "review_submit")
        .await
        .unwrap()
        .execute(json!({
            "task_id": other.id, "approve": true, "notes": "approved b",
            "reviewed_sha": other.report.reviewed_sha, "review_attempt": other.report.review_attempt,
        }))
        .await
        .0
        .unwrap();
    assert!(f.claim_of(f.ivy.id).await.is_none());
    {
        let _guard = f.orchestrator.lock(f.run.id).await;
        let mut run = f.store.get_run(f.run.id).await.unwrap();
        f.orchestrator.schedule(&mut run).await.unwrap();
    }
    let opened = f.until("a", TaskStatus::Reviewing).await;
    assert_eq!(opened.reviewer, Some(f.ivy.id));
    assert!(opened.progress.is_none(), "{opened:?}");
    let claim = f.claim_of(f.ivy.id).await.expect("Ivy holds the waiting review now");
    assert_eq!(
        (claim.task_id, claim.role),
        (Some(task.id), ClaimRole::Reviewer)
    );
    let checkout = opened.report.review_workspace.as_ref().unwrap();
    assert!(checkout.is_dir());
    assert_ne!(Some(checkout), opened.worktree.as_ref());
    assert_ne!(checkout, other_checkout);
    assert_eq!(opened.report.review_attempt, 1);
    assert_eq!(opened.report.reviewed_sha, opened.report.verified_sha);
}

// ---------------------------------------------------------------------------------------
// The end of a segment: home, and said in the teammate's event stream

#[tokio::test]
async fn a_segment_ends_when_its_task_does_and_the_teammate_goes_home() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let task = f.task_by_key("a").await;
    f.orchestrator
        .note_session(f.rex.id, "session-a".into())
        .await;

    f.orchestrator
        .task_cancel(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();

    assert!(f.claim_of(f.rex.id).await.is_none(), "let go");
    assert!(f.host.moves.lock().await.contains(&Move::Home(f.rex.id)));
    let rex = f.store.get_agent(f.rex.id).await.unwrap();
    assert_eq!(rex.cwd, f.run.repo, "home");
    assert!(
        rex.archived_at.is_none(),
        "a teammate is never archived for a task"
    );
    let ended = f.events().await.into_iter().find_map(|e| match e {
        EventKind::AgentSegmentEnded {
            id,
            key,
            title,
            status,
            session_id,
            ..
        } if id == f.rex.id => Some((key, title, status, session_id)),
        _ => None,
    });
    assert_eq!(
        ended,
        Some((
            "a".into(),
            task.title.clone(),
            TaskStatus::Cancelled,
            Some("session-a".into())
        ))
    );
}

// ---------------------------------------------------------------------------------------
// `fresh: false`: the conversation the teammate has now

#[tokio::test]
async fn fresh_false_takes_the_teammates_current_conversation_into_the_task() {
    let f = Fixture::new().await;
    f.create(json!([json!({
        "key": "a", "title": "task a", "assignee": f.rex.id, "fresh": false,
        "spec": spec("do a", &["a/"]),
    })]))
    .await;
    f.orchestrator.drain_relays().await;

    let segments = f.host.segments().await;
    assert_eq!(segments.len(), 1, "{segments:?}");
    assert_eq!(segments[0].2.session, SegmentSession::Keep);
    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.rex.id));
    assert!(!task.handoffs.last().unwrap().fresh);
    let told = f.host.notices.lock().await.clone();
    assert!(
        told.iter()
            .any(|n| n.contains("#a 交给 Rex") && n.contains("当前的对话")),
        "{told:?}"
    );
}

// ---------------------------------------------------------------------------------------
// Only the work group's teammates take tasks

#[tokio::test]
async fn a_task_cannot_be_given_to_someone_outside_the_team() {
    let f = Fixture::new().await;
    let stranger = agent("Zed", &f.run.repo);
    f.store.insert_agent(&stranger).await.unwrap();

    let err = f
        .orchestrator
        .task_create(
            &f.lead,
            json!({ "tasks": [planned("a", stranger.id, &["a/"])] }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no teammate named"), "{err}");
    assert!(f.store.list_tasks(f.run.id).await.unwrap().is_empty());

    // task_assign too.
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    let err = f
        .orchestrator
        .task_assign(&f.lead, json!({ "task": "a", "to": stranger.id }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not on this run's team"), "{err}");
}

#[tokio::test]
async fn task_assign_moves_a_started_task_to_another_teammate_without_cloning() {
    let f = Fixture::new().await;
    f.create(json!([planned("a", f.rex.id, &["a/"])])).await;
    f.orchestrator.drain_relays().await;
    let before = f.agents().await;

    f.orchestrator
        .task_assign(
            &f.lead,
            json!({ "task": "a", "to": f.max.id, "reason": "Rex is needed elsewhere" }),
        )
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;

    let task = f.task_by_key("a").await;
    assert_eq!(task.assignee, Some(f.max.id), "{task:?}");
    assert_eq!(f.agents().await, before);
    // Rex went home; Max moved into the same worktree in a new session.
    assert!(f.host.moves.lock().await.contains(&Move::Home(f.rex.id)));
    assert!(f.claim_of(f.rex.id).await.is_none());
    let segments = f.host.segments().await;
    let max = segments
        .iter()
        .find(|(who, ..)| *who == f.max.id)
        .expect("Max moved in");
    assert_eq!(Some(max.1.clone()), task.worktree);
    assert_eq!(max.2.session, SegmentSession::New);
    let card = task.handoffs.last().unwrap();
    assert_eq!((card.to, card.to_name.as_str()), (f.max.id, "Max"));
}

