use std::sync::atomic::Ordering;

use crossagents_core::{
    AgentClaim, ClaimRole, CoreError, RunPolicy, RunStatus, TaskId, TaskStatus,
};
use serde_json::json;

use super::tests_helpers::{Fixture, agent, short};

// ---------------------------------------------------------------------------------------
// 1. A verification that cannot finish leaves Verifying, as an unverified report

#[tokio::test]
async fn a_verification_whose_commit_fails_leaves_verifying() {
    let f = Fixture::new(&["cargo test"]).await;
    f.ws.cannot_commit.store(true, Ordering::SeqCst);

    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let task = f.settled().await;

    assert_eq!(task.status, TaskStatus::Passed, "{task:?}");
    let failure = task.report.failure.as_deref().unwrap_or_default();
    assert!(failure.contains("could not run"), "{failure}");
    assert!(failure.contains("index.lock"), "{failure}");
    assert!(task.report.verification.is_none(), "{task:?}");
    assert!(task.report.verified_sha.is_none(), "{task:?}");
    assert!(task.report.checks.is_empty(), "{task:?}");

    // Not stuck: a plain accept is refused (it counts as a failed check), and the issuer can
    // rework it or drop it.
    let refused = f
        .orchestrator
        .task_accept(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("not verified"), "{refused}");
    let reworked = f
        .orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "try again" }))
        .await
        .unwrap();
    assert_eq!(reworked["task"]["status"], "running", "{reworked}");
}

#[tokio::test]
async fn a_verification_whose_worktree_is_gone_leaves_verifying_and_can_be_dropped() {
    let f = Fixture::new(&["cargo test"]).await;
    let mut task = f.task().await;
    task.worktree = None;
    f.store.update_task(&task).await.unwrap();

    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let task = f.settled().await;

    assert_eq!(task.status, TaskStatus::Passed, "{task:?}");
    assert!(
        task.report
            .failure
            .as_deref()
            .is_some_and(|f| f.contains("no worktree")),
        "{task:?}"
    );
    // ...or drop it.
    let dropped = f
        .orchestrator
        .task_drop(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(dropped["task"]["status"], "cancelled", "{dropped}");
}

#[tokio::test]
async fn a_second_verification_that_fails_also_leaves_verifying() {
    let f = Fixture::new(&["cargo test"]).await;
    // A report that already waits, as after a restart.
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.interrupted = true;
    task.report.summary = Some("wrote a".into());
    f.store.update_task(&task).await.unwrap();
    f.ws.cannot_commit.store(true, Ordering::SeqCst);

    let asked = f
        .orchestrator
        .task_verify(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(asked["status"], "verifying", "{asked}");
    let task = f.settled().await;

    assert_eq!(task.status, TaskStatus::Passed, "{task:?}");
    assert!(
        task.report
            .failure
            .as_deref()
            .is_some_and(|f| f.contains("could not run")),
        "{task:?}"
    );
    // Its issuer is told what to decide, so the report does not sit there silently. The report
    // itself is not handed over: what needs deciding is the notice.
    f.host.wait_for_notice("nothing verified it").await;
    // The verification holds the run lock until it has queued all its relays.
    drop(f.orchestrator.lock(f.run.id).await);
    f.orchestrator.drain_relays().await;
    assert!(f.host.delivered_to(f.lead.id).await.is_empty());
    let told = f.host.notices.lock().await.join("\n");
    assert!(told.contains("task_verify"), "{told}");
}

// ---------------------------------------------------------------------------------------
// only_failed: rerun the checks that failed, keep the ones that passed

#[tokio::test]
async fn only_failed_reruns_the_failed_checks_and_keeps_the_passing_ones() {
    // A report that waits with one failed check (as when the checks' round could not send it
    // back, or a record from before the auto-rework). The rerun gets a passing answer.
    let f = Fixture::with_checks(&["check-a", "check-b"], vec![true]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("wrote a".into());
    task.report.checks = vec![
        crate::verify::test_check("check-a".into(), 0, String::new()),
        crate::verify::test_check("check-b".into(), 1, "boom".into()),
    ];
    let sha = "fake-head".to_owned();
    task.report.verified_sha = Some(sha.clone());
    task.record_verification_receipt(sha, task.spec.acceptance.clone(), None);
    f.store.update_task(&task).await.unwrap();

    let asked = f
        .orchestrator
        .task_verify(&f.lead, json!({ "task": "a", "only_failed": true }))
        .await
        .unwrap();
    assert_eq!(asked["status"], "verifying", "{asked}");
    let task = f.settled().await;

    // Only the failed command ran again; the passing result stands in the full list.
    let seen = f.checks.seen.lock().await.clone();
    assert_eq!(seen, vec![vec!["check-b".to_owned()]], "{seen:?}");
    assert_eq!(
        task.report
            .checks
            .iter()
            .map(|c| (c.command.as_str(), c.passed()))
            .collect::<Vec<_>>(),
        [("check-a", true), ("check-b", true)],
        "{task:?}"
    );
}

#[tokio::test]
async fn only_failed_with_nothing_failed_is_refused() {
    let f = Fixture::with_checks(&["check-a"], vec![true]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.checks = vec![crate::verify::test_check(
        "check-a".into(),
        0,
        String::new(),
    )];
    f.store.update_task(&task).await.unwrap();

    let refused = f
        .orchestrator
        .task_verify(&f.lead, json!({ "task": "a", "only_failed": true }))
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("no failed checks"),
        "{refused}"
    );
    // Nothing changed: the report still waits as it was, and its checks still stand.
    let task = f.task().await;
    assert_eq!(task.status, TaskStatus::Passed, "{task:?}");
    assert_eq!(task.report.checks.len(), 1, "{task:?}");
}

#[tokio::test]
async fn only_failed_reruns_a_declared_command_that_has_never_run() {
    let f = Fixture::new(&["check-a", "check-b"]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.checks = vec![crate::verify::test_check(
        "check-a".into(),
        0,
        String::new(),
    )];
    let first_id = task.report.checks[0].execution_id;
    task.report.verified_sha = Some("fake-head".into());
    task.record_verification_receipt("fake-head".into(), task.spec.acceptance.clone(), None);
    f.store.update_task(&task).await.unwrap();

    f.orchestrator
        .task_verify(&f.lead, json!({"task": "a", "only_failed": true}))
        .await
        .unwrap();
    let verified = f.settled().await;
    assert_eq!(
        f.checks.seen.lock().await.as_slice(),
        &[vec!["check-b".to_owned()]]
    );
    assert!(crossagents_core::CheckResult::matches_commands(
        &verified.report.checks,
        &verified.spec.acceptance,
    ));
    assert_eq!(verified.report.checks[0].execution_id, first_id);
}

// ---------------------------------------------------------------------------------------
// 2. A restart settles Verifying whether or not the worker is busy

#[tokio::test]
async fn a_restart_settles_verifying_even_with_continuations_and_a_busy_worker() {
    let f = Fixture::new(&["cargo test"]).await;
    let mut run = f.run().await;
    run.config.policy = serde_json::from_value::<RunPolicy>(json!({ "continuation": {} })).unwrap();
    f.store.update_run(&run).await.unwrap();
    f.host.busy.store(true, Ordering::SeqCst);
    // A second task still running: the one that must keep its own rule (busy + continuation
    // leaves it alone).
    let mut running = f.task().await;
    running.id = TaskId::new();
    running.key = "b".into();
    running.status = TaskStatus::Running;
    running.worktree = None;
    let running_id = running.id;
    f.store.insert_task(&running).await.unwrap();
    let mut verifying = f.task().await;
    verifying.status = TaskStatus::Verifying;
    verifying.report.verification = Some("token".into());
    f.store.update_task(&verifying).await.unwrap();

    f.orchestrator.resume().await.unwrap();

    let settled = f.store.get_task(verifying.id).await.unwrap();
    assert_eq!(settled.status, TaskStatus::Passed, "{settled:?}");
    assert!(settled.report.interrupted, "{settled:?}");
    assert!(settled.report.verification.is_none(), "{settled:?}");
    // The busy worker's running task is left for the continuation clock, as before.
    assert_eq!(
        f.store.get_task(running_id).await.unwrap().status,
        TaskStatus::Running
    );
}

// ---------------------------------------------------------------------------------------
// 3. Cancelling a run pre-empts a Verifying task cleanly

#[tokio::test]
async fn cancelling_a_run_preempts_a_verifying_task() {
    let f = Fixture::new(&["cargo test"]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Verifying;
    task.report.verification = Some("token".into());
    f.store.update_task(&task).await.unwrap();

    let cancelled = f.orchestrator.cancel(f.run.id).await.unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    assert_eq!(f.run().await.status, RunStatus::Cancelled);
    let task = f.task().await;
    assert_eq!(task.status, TaskStatus::Cancelled);
    assert!(task.report.verification.is_none(), "{task:?}");
    assert_eq!(task.report.failure.as_deref(), Some("run cancelled"));
}

#[tokio::test]
async fn cancelling_a_run_ignores_stop_agent_errors_with_verifying_task() {
    let f = Fixture::new(&["cargo test"]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Verifying;
    task.report.verification = Some("token".into());
    f.store.update_task(&task).await.unwrap();
    f.host.fail_stop.store(true, Ordering::SeqCst);

    let cancelled = f.orchestrator.cancel(f.run.id).await.unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    assert_eq!(f.run().await.status, RunStatus::Cancelled);
    let task = f.task().await;
    assert_eq!(task.status, TaskStatus::Cancelled);
    assert!(task.report.verification.is_none(), "{task:?}");
    assert!(f.store.list_claims(Some(f.run.id)).await.unwrap().is_empty());
    assert!(f.host.stop_calls.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn cancelling_a_run_completes_even_when_stop_agent_hangs() {
    let f = Fixture::new(&["cargo test"]).await;
    *f.orchestrator.cancel_timeout.lock().unwrap() = std::time::Duration::from_millis(40);
    f.host.hang_stop.store(true, Ordering::SeqCst);

    let started = std::time::Instant::now();
    let cancelled = f.orchestrator.cancel(f.run.id).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    assert_eq!(f.run().await.status, RunStatus::Cancelled);
    assert_eq!(f.task().await.status, TaskStatus::Cancelled);
}

// ---------------------------------------------------------------------------------------
// 4. An agent that cannot be let go of keeps its checkout and its build directory

#[tokio::test]
async fn an_agent_that_will_not_go_home_keeps_its_checkout_and_build_directory() {
    let f = Fixture::new(&["cargo test"]).await;
    let dir = f.task().await.worktree.unwrap();
    let target = f.worktrees.join(short(&f.run.id)).join("targets").join("a");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("lib.rlib"), b"built").unwrap();
    f.host.will_not_go_home.store(true, Ordering::SeqCst);

    let mut task = f.task().await;
    let problems = f.orchestrator.release_agents(&mut task).await;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Rex"), "{problems:?}");
    f.orchestrator
        .cleanup_worktree(&f.run().await, &task, true, problems.is_empty())
        .await;

    assert!(f.ws.removed().await.is_empty(), "nothing was removed");
    assert!(dir.exists(), "the checkout an agent may still use");
    assert!(target.join("lib.rlib").exists(), "and what it built in");
}

#[tokio::test]
async fn an_agent_that_cannot_be_archived_keeps_its_checkout() {
    let f = Fixture::new(&["cargo test"]).await;
    let mut task = f.task().await;
    let dir = task.worktree.clone().unwrap();
    // An execution session (fresh), which is archived rather than sent home.
    let mut session = agent("Rex-a", &f.run.repo);
    session.cwd = dir.clone();
    f.store.insert_team_agent(&session).await.unwrap();
    let mut work = f.store.get_work(f.run.work_id.unwrap()).await.unwrap();
    work.team.push(session.id);
    f.store.update_work(&work).await.unwrap();
    task.assignee = Some(session.id);
    f.store.update_task(&task).await.unwrap();
    f.store.release_agent(f.worker.id, f.run.id).await.unwrap();
    f.store
        .claim_agent(&AgentClaim::new(
            session.id,
            f.run.id,
            Some(task.id),
            ClaimRole::Worker,
            true,
        ))
        .await
        .unwrap();
    assert!(f.store.claim_of(session.id).await.unwrap().is_some());
    f.host.will_not_archive.store(true, Ordering::SeqCst);

    let problems = f.orchestrator.release_agents(&mut task).await;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("cannot be archived"), "{problems:?}");
    f.orchestrator
        .cleanup_worktree(&f.run().await, &task, true, problems.is_empty())
        .await;

    assert!(f.ws.removed().await.is_empty(), "nothing was removed");
    assert!(dir.exists(), "the checkout the session may still hold");
}

#[tokio::test]
async fn an_agent_that_goes_home_takes_its_checkout_with_it() {
    let f = Fixture::new(&["cargo test"]).await;
    let dir = f.task().await.worktree.unwrap();
    let mut task = f.task().await;

    let problems = f.orchestrator.release_agents(&mut task).await;
    assert!(problems.is_empty(), "{problems:?}");
    f.orchestrator
        .cleanup_worktree(&f.run().await, &task, true, problems.is_empty())
        .await;

    assert_eq!(f.ws.removed().await, vec![dir], "the control case");
}

// ---------------------------------------------------------------------------------------
// 5. A forced accept reports the commit it merged, not the one the checks saw

#[tokio::test]
async fn a_forced_accept_reports_the_commit_it_merged() {
    let f = Fixture::with_checks(&["cargo test"], vec![false]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("wrote a".into());
    task.report.checks = vec![crate::verify::test_check(
        "cargo test".into(),
        1,
        "boom".into(),
    )];
    task.report.verified_sha = Some("aaaaaaa".into());
    f.store.update_task(&task).await.unwrap();
    // What the forced merge commits is not what the checks ran on.
    *f.ws.head.lock().await = Some("bbbbbbb".into());

    let accepted = f
        .orchestrator
        .task_accept(
            &f.lead,
            json!({ "task": "a", "force": true, "reason": "the failure is unrelated" }),
        )
        .await
        .unwrap();

    assert_eq!(accepted["merged"], true, "{accepted}");
    assert_eq!(accepted["as"], "forced", "{accepted}");
    assert_eq!(
        accepted["merged_sha"], "bbbbbbb",
        "the commit the merge brought in, not the verified one: {accepted}"
    );
    assert_eq!(f.ws.merged().await, vec!["bbbbbbb".to_owned()]);
    let task = f.task().await;
    assert_eq!(task.report.merged_sha.as_deref(), Some("bbbbbbb"));
    assert!(task.report.forced.is_some());
}

// ---------------------------------------------------------------------------------------
// 6. Reporting again after a pass: a new round of work, or the same report again

#[tokio::test]
async fn reporting_new_work_after_a_pass_checks_it_again_and_relays_the_new_summary() {
    let f = Fixture::new(&["cargo test"]).await;
    *f.ws.head.lock().await = Some("1111111".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let first = f.settled().await;
    assert_eq!(first.status, TaskStatus::Passed, "{first:?}");
    assert_eq!(first.report.verified_sha.as_deref(), Some("1111111"));
    assert_eq!(*f.checks.rounds.lock().await, 1);
    f.host.wait_for_notice("waits for your acceptance").await;

    // The worker keeps working and reports the work it did after the checks.
    *f.ws.head.lock().await = Some("2222222".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "also fixed b".into())
        .await
        .unwrap();
    let second = f.settled().await;

    assert_eq!(second.status, TaskStatus::Passed, "{second:?}");
    assert_eq!(second.report.summary.as_deref(), Some("also fixed b"));
    assert_eq!(
        second.report.verified_sha.as_deref(),
        Some("2222222"),
        "the new work is what was checked"
    );
    assert!(second.report.failure.is_none(), "{second:?}");
    assert_eq!(
        *f.checks.rounds.lock().await,
        2,
        "a new round, checked again"
    );
    f.host.wait_for_notice("also fixed b").await;
    let told = f.host.notices.lock().await.clone();
    assert!(
        told.iter()
            .rfind(|n| n.contains("waits for your acceptance"))
            .is_some_and(|n| n.contains("also fixed b")),
        "the issuer's notice carries the new summary: {told:?}"
    );
}

#[tokio::test]
async fn reporting_the_same_report_again_does_not_check_it_again() {
    let f = Fixture::new(&["cargo test"]).await;
    *f.ws.head.lock().await = Some("1111111".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let first = f.settled().await;
    assert_eq!(first.status, TaskStatus::Passed, "{first:?}");
    // The status is stored before the asynchronous issuer notification is delivered.
    // Wait for that first notification before measuring whether a retry sends another.
    f.host.wait_for_notice("waits for your acceptance").await;

    // The same call again, with nothing done since: a retried call, not a new round.
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    // The retry takes the run lock after the verifier has queued its relays.
    f.orchestrator.drain_relays().await;
    let again = f.task().await;

    assert_eq!(again.status, TaskStatus::Passed, "{again:?}");
    assert_eq!(again.report.summary.as_deref(), Some("wrote a"));
    assert_eq!(again.report.verified_sha.as_deref(), Some("1111111"));
    assert_eq!(*f.checks.rounds.lock().await, 1, "nothing to check again");
    let accepts = f
        .host
        .notices
        .lock()
        .await
        .iter()
        .filter(|n| n.contains("waits for your acceptance"))
        .count();
    assert_eq!(accepts, 1, "its issuer is not told the same report twice");
}

/// The project's checks declared `level = "task"` run on every task after its own
/// acceptance; the rest wait for the run's end.
#[tokio::test]
async fn a_task_runs_the_project_s_task_level_checks_after_its_own() {
    let f = Fixture::new(&["cargo test"]).await;
    let dir = f.task().await.worktree.unwrap();
    std::fs::write(
        dir.join("crossagents.toml"),
        r#"[run]
checks = [
    { command = "fast", level = "task" },
    { command = "cargo test", level = "task" },
    { command = "gui only", level = "task", paths = ["apps/gui"] },
    "slow",
]
"#,
    )
    .unwrap();
    *f.ws.changed.lock().await = vec!["crates/a.rs".into()];
    *f.ws.head.lock().await = Some("1111111".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let task = f.settled().await;
    assert_eq!(task.status, TaskStatus::Passed, "{task:?}");
    assert_eq!(
        f.checks.seen.lock().await.last().unwrap(),
        &["cargo test".to_owned(), "fast".to_owned()],
        "its own first, the project's once, none for other paths, none for landing"
    );
    assert_eq!(task.report.checks.len(), 2);
}

/// Sent back and reported again on the same commit with nothing changed: the checks that
/// passed on it stand, and do not run again.
#[tokio::test]
async fn a_report_on_a_commit_that_passed_already_does_not_run_the_checks_again() {
    let f = Fixture::new(&["cargo test"]).await;
    *f.ws.head.lock().await = Some("1111111".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let first = f.settled().await;
    assert_eq!(first.status, TaskStatus::Passed, "{first:?}");
    assert_eq!(*f.checks.rounds.lock().await, 1);
    assert_eq!(
        first.report.passed_on.as_ref().map(|p| p.sha.as_str()),
        Some("1111111")
    );
    // As a rework leaves it: back to the worker, the last results cleared.
    let mut task = f.task().await;
    task.status = TaskStatus::Running;
    task.report.checks.clear();
    task.report.verified_sha = None;
    f.store.update_task(&task).await.unwrap();
    f.orchestrator
        .complete(
            &f.worker,
            f.task.id,
            "nothing to change: it was right".into(),
        )
        .await
        .unwrap();
    let second = f.settled().await;
    assert_eq!(second.status, TaskStatus::Passed, "{second:?}");
    assert_eq!(
        *f.checks.rounds.lock().await,
        1,
        "the same commit is not checked twice"
    );
    assert_eq!(second.report.verified_sha.as_deref(), Some("1111111"));
    assert!(second.report.checks.iter().all(|c| c.passed()) && second.report.checks.len() == 1);

    // A new commit is checked again.
    let mut task = f.task().await;
    task.status = TaskStatus::Running;
    f.store.update_task(&task).await.unwrap();
    *f.ws.head.lock().await = Some("2222222".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "fixed b too".into())
        .await
        .unwrap();
    f.settled().await;
    assert_eq!(*f.checks.rounds.lock().await, 2);
}

#[tokio::test]
async fn uncommitted_work_after_a_pass_is_checked_again_even_with_the_same_summary() {
    let f = Fixture::new(&["cargo test"]).await;
    *f.ws.head.lock().await = Some("1111111".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    assert_eq!(f.settled().await.status, TaskStatus::Passed);

    // A fix left in the checkout, not committed: the old checks did not see it.
    f.ws.dirty.lock().await.push("src/lib.rs".into());
    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote a".into())
        .await
        .unwrap();
    let second = f.settled().await;

    assert_eq!(second.status, TaskStatus::Passed, "{second:?}");
    assert_eq!(*f.checks.rounds.lock().await, 2);
}

#[tokio::test]
async fn concurrent_finish_is_idempotent_and_emits_one_notice() {
    let f = Fixture::new(&[]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Merged;
    f.store.update_task(&task).await.unwrap();

    // Hold the run lock while both finish calls pass the pre-lock check and queue at self.lock(id).
    let guard = f.orchestrator.lock(f.run.id).await;
    let o1 = f.orchestrator.clone();
    let o2 = f.orchestrator.clone();
    let id = f.run.id;
    let h1 = tokio::spawn(async move { o1.finish(id, Some("first".into()), false).await });
    let h2 = tokio::spawn(async move { o2.finish(id, Some("second".into()), false).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    drop(guard);

    let r1 = h1.await.unwrap().unwrap();
    let r2 = h2.await.unwrap().unwrap();
    assert!(r1.status.is_terminal());
    assert!(r2.status.is_terminal());
    assert_eq!(r1.status, r2.status);
    assert_eq!(r1.summary, r2.summary);

    let notices: Vec<_> = f
        .store
        .list_human_items(false)
        .await
        .unwrap()
        .into_iter()
        .filter(|i| {
            i.run_id == Some(id) && i.kind == crossagents_core::HumanItemKind::Notice
        })
        .collect();
    assert_eq!(notices.len(), 1, "expected exactly one closing notice: {notices:?}");
}

#[tokio::test]
async fn finish_counts_open_tasks_under_the_run_lock() {
    let f = Fixture::new(&[]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Merged;
    f.store.update_task(&task).await.unwrap();

    // `finish` queues at the run's lock while the task is still closed; the task reopens
    // before it gets the lock. Counting open tasks before locking would close the run over it.
    let guard = f.orchestrator.lock(f.run.id).await;
    let o = f.orchestrator.clone();
    let id = f.run.id;
    let finishing = tokio::spawn(async move { o.finish(id, None, false).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    task.status = TaskStatus::Running;
    f.store.update_task(&task).await.unwrap();
    drop(guard);

    let err = finishing.await.unwrap().unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "{err:?}");
    let run = f.store.get_run(id).await.unwrap();
    assert!(!run.status.is_terminal(), "{run:?}");
}

#[tokio::test]
async fn reply_closes_question_begins_new_attempt_run() {
    let f = Fixture::new(&[]).await;
    let asked = f
        .orchestrator
        .ask(&f.worker, f.task.id, "which format?".into())
        .await
        .unwrap();
    let question_id: crossagents_core::MessageId =
        serde_json::from_value(asked["question_id"].clone()).unwrap();
    assert_eq!(f.task().await.status, TaskStatus::WaitingAnswer);

    f.orchestrator
        .reply_closes_question(&f.lead, question_id)
        .await;

    let task = f.task().await;
    assert_eq!(task.status, TaskStatus::Running);
    assert!(task.report.question.is_none());
    assert!(task.report.question_message.is_none());
    assert_eq!(
        task.runs.last().map(|r| r.outcome),
        Some(crossagents_core::TaskRunOutcome::Running)
    );
    assert_eq!(task.runs.last().and_then(|r| r.agent), Some(f.worker.id));
}

#[tokio::test]
async fn task_progress_rejects_terminal_task() {
    let f = Fixture::new(&[]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Merged;
    f.store.update_task(&task).await.unwrap();

    let err = f
        .orchestrator
        .task_progress(&f.worker, json!({ "task": "a", "text": "still going" }))
        .await
        .unwrap_err();
    assert!(
        matches!(err, crossagents_core::CoreError::Conflict(_)),
        "{err}"
    );
}

#[tokio::test]
async fn run_spawn_rejects_vendor_word_name() {
    let f = Fixture::new(&[]).await;
    let err = f
        .orchestrator
        .agent_spawn(&f.lead, json!({ "name": "claude" }))
        .await
        .unwrap_err();
    assert!(
        matches!(err, crossagents_core::CoreError::Conflict(ref msg) if msg.contains("vendor or model word")),
        "{err}"
    );
}

#[tokio::test]
async fn workspace_run_uses_orchestrator_verifier() {
    let f = Fixture::new(&[]).await;
    let out = f
        .orchestrator
        .workspace_run(
            &f.lead,
            json!({ "task": "a", "command": "echo check-via-verifier" }),
        )
        .await
        .unwrap();
    let outcome: crossagents_core::exec::ExecutionOutcome =
        serde_json::from_value(out["outcome"].clone()).unwrap();
    assert!(outcome.passed());
    assert!(out.get("passed").is_none() && out.get("exit_code").is_none());
    assert_eq!(
        f.checks.seen.lock().await.as_slice(),
        &[vec!["echo check-via-verifier".to_owned()]]
    );
}

#[tokio::test]
async fn historical_unproven_checks_cannot_be_promoted_by_a_diagnostic_check() {
    let f = Fixture::with_checks(&["check"], vec![true]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("same report".into());
    task.report.verified_sha = Some("fake-head".into());
    task.record_verification_receipt("fake-head".into(), task.spec.acceptance.clone(), None);
    task.report.checks = serde_json::from_value(json!([{
        "command": "check", "passed": true, "exit_code": 0, "output": "old"
    }]))
    .unwrap();
    task.report.passed_on = Some(crossagents_core::PassedChecks {
        sha: "fake-head".into(),
        checks: task.report.checks.clone(),
    });
    f.store.update_task(&task).await.unwrap();

    let diagnostic = f
        .orchestrator
        .checks_run(&f.lead, json!({"task": "a"}))
        .await
        .unwrap();
    let checks: Vec<crossagents_core::CheckResult> =
        serde_json::from_value(diagnostic["checks"].clone()).unwrap();
    let expected: Vec<String> =
        serde_json::from_value(diagnostic["expected_commands"].clone()).unwrap();
    assert!(crossagents_core::CheckResult::matches_commands(
        &checks, &expected
    ));
    assert!(diagnostic.get("passed").is_none());
    let stored = f.task().await;
    assert_eq!(stored.report.checks, task.report.checks);
    assert!(!stored.report.checks[0].passed());
    let rejected = f
        .orchestrator
        .task_accept(&f.lead, json!({"task": "a"}))
        .await
        .unwrap_err();
    assert!(
        rejected
            .to_string()
            .contains("checks did not all run and pass"),
        "{rejected}"
    );

    // The old receipt, SHA, summary and cached results cannot suppress a real verification.
    f.orchestrator
        .complete(&f.worker, task.id, "same report".into())
        .await
        .unwrap();
    let verified = f.settled().await;
    assert!(crossagents_core::CheckResult::matches_commands(
        &verified.report.checks,
        &task.spec.acceptance,
    ));
    assert!(verified.report.checks[0].execution_id.is_some());
    assert_eq!(*f.checks.rounds.lock().await, 2); // diagnostic plus formal verification
    f.orchestrator
        .complete(&f.worker, task.id, "same report".into())
        .await
        .unwrap();
    assert_eq!(*f.checks.rounds.lock().await, 2); // actual verified result can be reused
}

#[tokio::test]
async fn real_git_checks_persist_execution_evidence_and_landing_distinguishes_exit_75() {
    use crossagents_core::exec::{self, Completion, ExecutionOutcome, NotStartedReason, RootExit};
    use crossagents_core::{EventBus, EventKind};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    async fn git(dir: &Path, args: &[&str]) {
        let result = tokio::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        assert!(result.status.success(), "{args:?}: {:?}", result);
    }

    let command = "git rev-parse --verify HEAD && exit 75";
    let f = Fixture::new(&[command]).await;
    let locks = f._home.path().join("locks");
    let orchestrator = crate::engine::Orchestrator::new(
        f.store.clone(),
        Arc::new(EventBus::new(f.store.clone())),
        f.host.clone(),
        crate::engine::OrchestratorConfig {
            worktrees: f.worktrees.clone(),
            locks: locks.clone(),
            tool_dirs: Vec::new(),
            build_cache_limit: u64::MAX,
        },
    );
    let repo = &f.run.repo;
    git(repo, &["init", "-b", "main"]).await;
    std::fs::write(
        repo.join("crossagents.toml"),
        format!("[run]\nchecks = [\"{command}\"]\ntimeout_secs = 3\n[resources]\nbuild = {{ path = \"{{build}}/assets\" }}\n"),
    ).unwrap();
    git(repo, &["add", "."]).await;
    git(repo, &["commit", "--no-gpg-sign", "-m", "base"]).await;
    let integration = orchestrator.integration_path(&f.run);
    let task_dir = f.task.worktree.as_ref().unwrap();
    git(
        repo,
        &[
            "worktree",
            "add",
            "-b",
            &f.run.branch,
            integration.to_str().unwrap(),
            "main",
        ],
    )
    .await;
    git(
        repo,
        &[
            "worktree",
            "add",
            "-b",
            f.task.branch.as_deref().unwrap(),
            task_dir.to_str().unwrap(),
            &f.run.branch,
        ],
    )
    .await;
    std::fs::write(integration.join("change.txt"), "changed").unwrap();
    git(&integration, &["add", "."]).await;
    git(&integration, &["commit", "--no-gpg-sign", "-m", "change"]).await;

    let workspace_run = orchestrator
        .workspace_run(&f.lead, json!({"task": "a", "command": command}))
        .await
        .unwrap();
    let outcome: ExecutionOutcome =
        serde_json::from_value(workspace_run["outcome"].clone()).unwrap();
    assert_eq!(outcome.exit_code(), Some(75));
    assert!(!outcome.passed());
    assert!(workspace_run.get("exit_code").is_none() && workspace_run.get("passed").is_none());
    assert_eq!(workspace_run["outcome"]["root"]["code"], 75);
    let events = f.store.events_since(0, 100).await.unwrap();
    let event = events
        .iter()
        .find_map(|e| match &e.kind {
            EventKind::TaskCommand {
                execution_id,
                outcome,
                ..
            } => Some((execution_id, outcome)),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(event.0).unwrap(),
        workspace_run["execution_id"]
    );
    assert_eq!(
        serde_json::to_value(event.1).unwrap(),
        workspace_run["outcome"]
    );
    let checked = orchestrator
        .checks_run(&f.lead, json!({"task": "a"}))
        .await
        .unwrap();
    let task = f.task().await;
    assert_eq!(
        serde_json::to_value(&task.report.checks).unwrap(),
        checked["checks"]
    );
    assert_eq!(task.report.checks[0].exit_code(), Some(75));

    let resources = crate::workspace::worktree_run_env(&f.worktrees, &integration)
        .unwrap()
        .unwrap()
        .resources;
    for resource in &resources {
        std::fs::create_dir_all(&resource.path).unwrap();
    }
    let request = exec::Request::new(
        "another real resource holder",
        resources
            .into_iter()
            .map(|r| exec::Resource::new(r.name, r.path, r.access))
            .collect(),
    );
    let held = exec::acquire(&locks, &request, |_| {}).await.unwrap();
    let blocked = orchestrator
        .run_finish_tool(&f.lead, json!({"summary": "done"}))
        .await
        .unwrap_err();
    assert!(blocked.to_string().contains("did not run"), "{blocked}");
    let run = f.run().await;
    assert_eq!(run.checks[0].exit_code(), None);
    assert!(matches!(
        run.checks[0].outcome,
        ExecutionOutcome::NotStarted {
            reason: NotStartedReason::LockTimeout,
            ..
        }
    ));
    drop(held);

    let failed = tokio::time::timeout(
        Duration::from_secs(30),
        orchestrator.run_finish_tool(&f.lead, json!({"summary": "done"})),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        failed
            .to_string()
            .contains("checks (crossagents.toml) failed"),
        "{failed}"
    );
    let run = f.run().await;
    assert_eq!(run.checks[0].exit_code(), Some(75));
    assert!(matches!(
        run.checks[0].outcome,
        ExecutionOutcome::Started {
            root: RootExit::Exited { code: 75 },
            completion: Completion::Finished,
            ..
        }
    ));
    assert_eq!(run.status, RunStatus::Running);
}
