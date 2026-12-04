use std::sync::atomic::Ordering;

use chrono::Utc;
use crossagents_core::{AgentId, RunId, RunStatus, TaskId, TaskStatus};

use super::tests_helpers::{Fixture, agent, short};

#[tokio::test]
async fn deleting_after_release_failure_keeps_checkout_and_targets() {
    let f = Fixture::new(&[]).await;
    let dir = f.task().await.worktree.unwrap();
    let target = f.worktrees.join(short(&f.run.id)).join("targets/a");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("cache"), "compiled").unwrap();
    f.host.will_not_go_home.store(true, Ordering::SeqCst);
    let mut run = f.run().await;
    run.status = RunStatus::Cancelled;
    f.store.update_run(&run).await.unwrap();
    let done = f
        .orchestrator
        .delete_run(run.id, crate::DeleteRun::default())
        .await
        .unwrap();
    assert!(!done.warnings.is_empty());
    assert!(f.ws.removed().await.is_empty());
    assert!(dir.exists());
    assert!(target.join("cache").exists());
}

/// run-cleanup ①: a run that ended loses its build directories, except the tree of a task
/// still being verified, whose checks may be writing there.
#[tokio::test]
async fn a_finished_run_loses_its_targets_but_not_a_verifying_tree() {
    let f = Fixture::new(&[]).await;
    let targets = f.worktrees.join(short(&f.run.id)).join("targets");
    for tree in ["a", "integration", "gone"] {
        std::fs::create_dir_all(targets.join(tree)).unwrap();
        std::fs::write(targets.join(tree).join("cache"), "compiled").unwrap();
    }
    let mut task = f.task().await;
    task.status = TaskStatus::Verifying;
    f.store.update_task(&task).await.unwrap();

    // Still open: nothing goes.
    f.orchestrator.remove_finished_targets(&f.run().await).await;
    assert!(targets.join("integration/cache").exists());

    let mut run = f.run().await;
    run.status = RunStatus::Completed;
    f.store.update_run(&run).await.unwrap();
    f.orchestrator.remove_finished_targets(&run).await;
    assert!(targets.join("a/cache").exists(), "#a is being verified");
    assert!(!targets.join("integration").exists());
    assert!(!targets.join("gone").exists());
    assert!(
        task.worktree.unwrap().exists(),
        "only build directories go, not checkouts"
    );

    // Its checks done, the last one goes too.
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    f.store.update_task(&task).await.unwrap();
    f.orchestrator.remove_finished_targets(&run).await;
    assert!(!targets.exists());
}

/// run-cleanup ③: at startup, a `<short>` directory no run owns (a delete Windows did not let
/// finish) goes, and so do the build directories of runs that ended; an open run's, an
/// agent's directory and a tree being verified stay.
#[tokio::test]
async fn the_startup_sweep_retries_what_a_cleanup_left_behind() {
    let f = Fixture::new(&[]).await;
    let orphan = f.worktrees.join("deadbeef");
    std::fs::create_dir_all(orphan.join("integration/src")).unwrap();
    std::fs::create_dir_all(orphan.join("targets/integration")).unwrap();
    // An agent still lives in another orphaned directory: never pulled out from under it.
    let lived_in = f.worktrees.join("cafef00d").join("integration");
    std::fs::create_dir_all(&lived_in).unwrap();
    let mut resident = agent("Mo", &f.run.repo);
    resident.cwd = lived_in.clone();
    f.store.insert_agent(&resident).await.unwrap();
    // The fixture's run is open: its build directory stays.
    let open_target = f.worktrees.join(short(&f.run.id)).join("targets/a");
    std::fs::create_dir_all(&open_target).unwrap();
    // A run that ended, with one tree still being verified.
    let mut ended = f.run().await;
    ended.id = RunId::new();
    ended.status = RunStatus::Failed;
    ended.branch = "crossagents/ended".into();
    f.store.insert_run(&ended).await.unwrap();
    let ended_targets = f.worktrees.join(short(&ended.id)).join("targets");
    let mut verifying = f.task().await;
    verifying.id = TaskId::new();
    verifying.run_id = ended.id;
    verifying.key = "v".into();
    verifying.status = TaskStatus::Verifying;
    verifying.worktree = Some(f.worktrees.join(short(&ended.id)).join("v"));
    f.store.insert_task(&verifying).await.unwrap();
    for tree in ["v", "integration"] {
        std::fs::create_dir_all(ended_targets.join(tree)).unwrap();
    }

    f.orchestrator.sweep_worktrees().await;

    assert!(!orphan.exists(), "no run owns it");
    assert!(lived_in.exists(), "an agent's directory stays");
    assert!(open_target.exists(), "an open run's build directory stays");
    assert!(
        ended_targets.join("v").exists(),
        "a tree being verified stays"
    );
    assert!(!ended_targets.join("integration").exists());
}

/// A historical source-chat relation remains on the stored run without delivering
/// the team's new result into the separate chat.
#[tokio::test]
async fn closing_a_legacy_round_retains_history_without_waking_its_source_chat() {
    let f = Fixture::new(&[]).await;
    let chat = AgentId::new();
    let mut run = f.run.clone();
    run.origin_chat_id = Some(chat);
    run.summary = Some("Added notes.txt".into());
    f.orchestrator.set_run_status(&mut run, RunStatus::Completed, None).await.unwrap();
    let stored = f.store.get_run(run.id).await.unwrap();
    assert_eq!(stored.origin_chat_id, Some(chat));
    let history = f.store.list_run_history(None).await.unwrap();
    assert!(history.iter().any(|entry| entry.run_id == run.id && entry.summary.as_deref() == Some("Added notes.txt")));
    assert!(f.host.delivered_to(chat).await.is_empty());
}

#[tokio::test]
async fn cancelling_a_legacy_round_does_not_deliver_into_the_source_chat() {
    let f = Fixture::new(&[]).await;
    let chat = AgentId::new();
    let mut run = f.run.clone();
    run.origin_chat_id = Some(chat);
    f.orchestrator.set_run_status(&mut run, RunStatus::Cancelled, None).await.unwrap();
    assert_eq!(f.store.get_run(run.id).await.unwrap().origin_chat_id, Some(chat));
    assert!(f.host.delivered_to(chat).await.is_empty());
}

/// A run that ends leaves its history in the workspace, and deleting it afterwards keeps that
/// record: runs do not come back, what they did stays readable.
#[tokio::test]
async fn a_finished_run_leaves_its_history_behind() {
    let f = Fixture::new(&[]).await;
    let mut run = f.run().await;
    run.summary = Some("did a".into());
    f.store.update_run(&run).await.unwrap();

    f.orchestrator
        .set_run_status(&mut run, RunStatus::Completed, None)
        .await
        .unwrap();

    let history = f.store.list_run_history(Some(&run.repo)).await.unwrap();
    assert_eq!(history.len(), 1);
    let entry = &history[0];
    assert_eq!(entry.run_id, run.id);
    assert_eq!(entry.status, RunStatus::Completed);
    assert_eq!(entry.summary.as_deref(), Some("did a"));
    assert!(entry.ended_at.is_some(), "{entry:?}");
    // Its task as it was, with the worker's name rather than an id that would mean nothing.
    assert_eq!(entry.tasks.len(), 1);
    assert_eq!(entry.tasks[0].key, "a");
    assert_eq!(entry.tasks[0].assignee.as_deref(), Some("Rex"));
    assert!(!entry.deleted);

    // The landing is part of what it did: a later write keeps the record, with the landing.
    run.landed = Some(crossagents_core::Landing {
        mode: crossagents_core::LandMode::Merge,
        by: "Ada".into(),
        reference: "c0ffee1".into(),
        at: Utc::now(),
    });
    f.store.update_run(&run).await.unwrap();
    f.orchestrator.record_history(&run).await;
    let history = f.store.list_run_history(Some(&run.repo)).await.unwrap();
    assert_eq!(history.len(), 1, "one record, updated in place");
    assert_eq!(
        history[0].landed.as_ref().map(|l| l.reference.as_str()),
        Some("c0ffee1")
    );

    // Deleting the run keeps the record, marked as a run that is gone.
    f.store.delete_run(run.id).await.unwrap();
    let history = f.store.list_run_history(Some(&run.repo)).await.unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].deleted);
    assert_eq!(history[0].tasks.len(), 1);
}

#[tokio::test]
async fn requeue_never_reuses_an_issued_review_attempt() {
    let f = Fixture::new(&[]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.review_attempt = 2;
    f.store.update_task(&task).await.unwrap();
    f.orchestrator
        .task_drop(&f.lead, serde_json::json!({ "task": "a", "requeue": true }))
        .await
        .unwrap();
    assert_eq!(f.task().await.report.review_attempt, 2);
}

#[tokio::test]
async fn a_repeated_review_is_refused_and_changes_nothing() {
    use crate::review::Submission;
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    // A task in review round 1, reading the verified commit `abc`.
    let mut task = f.task().await;
    task.status = TaskStatus::Reviewing;
    task.reviewer = Some(reviewer.id);
    task.report.verified_sha = Some("abc".into());
    task.report.reviewed_sha = Some("abc".into());
    task.report.review_attempt = 1;
    task.record_verification_receipt("abc".into(), task.spec.acceptance.clone(), None);
    f.store.update_task(&task).await.unwrap();

    // The first verdict lands.
    f.orchestrator
        .review(
            &reviewer,
            task.id,
            Submission {
                approve: true,
                notes: "lgtm".into(),
                findings: Vec::new(),
                verdict: None,
                reviewed_sha: Some("abc".into()),
                review_attempt: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(f.task().await.status, TaskStatus::Passed);

    // The same round again, with a change request this time: refused, nothing moves.
    let finding = crate::review::FindingInput {
        id: None,
        severity: crossagents_core::model::ReviewSeverity::P0,
        confidence: 0.9,
        file: None,
        line: None,
        title: "late".into(),
        detail: None,
        blocking: None,
        basis: None,
        verify: None,
    }
    .into_finding();
    let err = f
        .orchestrator
        .review(
            &reviewer,
            task.id,
            Submission {
                approve: false,
                notes: "again".into(),
                findings: vec![finding],
                verdict: None,
                reviewed_sha: Some("abc".into()),
                review_attempt: 1,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already came in"), "{err}");
    let after = f.task().await;
    assert_eq!(after.status, TaskStatus::Passed);
    assert_eq!(after.report.review.as_deref(), Some("lgtm"));
    assert_eq!(after.report.review_returns, 0);
    assert_eq!(after.attempts, task.attempts);
}

// ---------------------------------------------------------------------------------------
// 9. A review is bound to its commit; a reviewed task is accepted only on that approval; the
//    acceptance notice is settled on every path that leaves it; a restart gives the work back

