use crossagents_core::{Agent, CoreError, TaskStatus};
use serde_json::json;

use super::tests_helpers::{Fixture, agent};

/// A task in review round `round`, reading `commit`, with `reviewer` as its reviewer.
async fn in_review(f: &Fixture, reviewer: &Agent, round: u32, commit: &str) {
    f.fake_review(reviewer, round, commit, true).await;
}

#[tokio::test]
async fn a_verdict_that_names_no_commit_is_refused_and_changes_nothing() {
    use crate::review::Submission;
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    in_review(&f, &reviewer, 1, "abc").await;

    let err = f
        .orchestrator
        .review(
            &reviewer,
            f.task.id,
            Submission {
                approve: true,
                notes: "lgtm".into(),
                findings: Vec::new(),
                verdict: None,
                reviewed_sha: None,
                review_attempt: 1,
            },
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("say which commit you reviewed"),
        "{err}"
    );
    let after = f.task().await;
    assert_eq!(after.status, TaskStatus::Reviewing);
    assert_eq!(after.reviewer, Some(reviewer.id));
    assert!(after.report.review.is_none(), "{after:?}");
}

#[tokio::test]
async fn a_late_verdict_for_an_earlier_commit_is_refused_in_the_next_round() {
    use crate::review::Submission;
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    // Round 2 reads `new`; a verdict that was written for round 1's `old` must not land on it.
    in_review(&f, &reviewer, 2, "new").await;

    let err = f
        .orchestrator
        .review(
            &reviewer,
            f.task.id,
            Submission {
                approve: true,
                notes: "late".into(),
                findings: Vec::new(),
                verdict: None,
                reviewed_sha: Some("old".into()),
                review_attempt: 2,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("stale"), "{err}");
    let after = f.task().await;
    assert_eq!(after.status, TaskStatus::Reviewing);
    assert!(after.report.review.is_none(), "{after:?}");
}

#[tokio::test]
async fn a_late_verdict_for_the_same_commit_cannot_land_on_the_next_round() {
    use crate::review::Submission;
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    in_review(&f, &reviewer, 2, "same").await;
    let before = f.task().await;
    let err = f
        .orchestrator
        .review(
            &reviewer,
            f.task.id,
            Submission {
                approve: true,
                notes: "stale".into(),
                findings: Vec::new(),
                verdict: None,
                reviewed_sha: Some("same".into()),
                review_attempt: 1,
            },
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("review attempt 1 is stale"),
        "{err}"
    );
    assert_eq!(f.task().await, before);
}

#[tokio::test]
async fn a_verdict_on_the_short_form_of_the_round_commit_lands_and_other_commits_do_not() {
    use crate::review::Submission;
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    let commit = "3f9a1c2b7d4e8f05a6b7c8d9e0f1a2b3c4d5e6f7";
    in_review(&f, &reviewer, 1, commit).await;
    let submit = |sha: &str| Submission {
        approve: true,
        notes: "lgtm".into(),
        findings: Vec::new(),
        verdict: None,
        reviewed_sha: Some(sha.into()),
        review_attempt: 1,
    };

    // Another commit, one that only shares a few leading characters, and a short prefix that
    // is too short to name a commit: each is refused, and nothing moves.
    for other in ["3f9a1c2c", "aaaaaaaa", "3f9a1c"] {
        let err = f
            .orchestrator
            .review(&reviewer, f.task.id, submit(other))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("stale"), "{other}: {err}");
        assert!(
            err.to_string().contains(commit),
            "full commit in the refusal: {err}"
        );
        let after = f.task().await;
        assert_eq!(after.status, TaskStatus::Reviewing, "{other}");
        assert!(after.report.review.is_none(), "{other}: {after:?}");
    }

    // The eight-character form the brief's short log shows, in any case and with spaces,
    // is the same commit: the verdict lands.
    f.orchestrator
        .review(&reviewer, f.task.id, submit("  3F9A1C2B "))
        .await
        .unwrap();
    let after = f.task().await;
    assert_eq!(after.status, TaskStatus::Passed, "{after:?}");
    assert_eq!(after.report.review.as_deref(), Some("lgtm"));
}

#[tokio::test]
async fn a_reviewed_task_is_accepted_plainly_only_on_the_commit_its_review_approved() {
    let f = Fixture::with_checks(&["cargo test"], vec![true]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("wrote a".into());
    task.report.checks = vec![crate::verify::test_check(
        "cargo test".into(),
        0,
        String::new(),
    )];
    task.report.verified_sha = Some("aaaaaaa".into());
    task.report.review_attempt = 1;
    task.report.verdict = Some(crossagents_core::model::ReviewVerdict::Merge);
    // The review read another commit than the one the checks verified.
    task.report.reviewed_sha = Some("bbbbbbb".into());
    task.record_verification_receipt("aaaaaaa".into(), task.spec.acceptance.clone(), None);
    f.store.update_task(&task).await.unwrap();
    *f.ws.head.lock().await = Some("aaaaaaa".into());

    let err = f
        .orchestrator
        .task_accept(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("its review did not approve this commit"),
        "{err}"
    );

    // The review read the verified commit: a plain accept goes through.
    task.report.reviewed_sha = Some("aaaaaaa".into());
    f.store.update_task(&task).await.unwrap();
    let err = f
        .orchestrator
        .task_accept(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("its review did not approve this commit"),
        "{err}"
    );
    task.report.review_workspace = Some(
        crate::workspace::ReviewWorkspace::new(
            &f.orchestrator.review_root(&f.run),
            &task,
            1,
            "aaaaaaa".into(),
        )
        .path,
    );
    f.store.update_task(&task).await.unwrap();
    let accepted = f
        .orchestrator
        .task_accept(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(accepted["merged"], true, "{accepted}");
    assert_eq!(accepted["as"], "verified", "{accepted}");
}

/// The acceptance notices of the task, in the order they were given.
async fn accept_notices(f: &Fixture) -> Vec<String> {
    let prefix = format!("task:{}:accept: ", f.task.id);
    f.host
        .notices
        .lock()
        .await
        .iter()
        .filter(|n| n.starts_with(&prefix))
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_task_that_waited_to_be_accepted_gets_its_notice_again_after_a_restart() {
    let f = Fixture::new(&[]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("wrote a".into());
    task.report.verified_sha = Some("aaaaaaa".into());
    f.store.update_task(&task).await.unwrap();

    f.orchestrator.resume().await.unwrap();

    let notices = accept_notices(&f).await;
    assert!(
        notices
            .last()
            .is_some_and(|n| n.contains("#a waits for your acceptance")),
        "{notices:?}"
    );
}

#[tokio::test]
async fn a_review_whose_reviewer_is_gone_after_a_restart_is_the_lead_s_decision() {
    let f = Fixture::new(&[]).await;
    // The reviewer's session is not in the store any more.
    let reviewer = agent("critic", f._home.path());
    f.fake_review(&reviewer, 1, "abc", false).await;

    f.orchestrator.resume().await.unwrap();

    let notices = f.host.notices.lock().await.join("\n");
    assert!(notices.contains("its reviewer is gone"), "{notices}");
}

#[tokio::test]
async fn re_reporting_a_waiting_task_settles_its_acceptance_notice() {
    let f = Fixture::with_checks(&[], vec![]).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.summary = Some("wrote a".into());
    task.report.verified_sha = Some("1111111".into());
    f.store.update_task(&task).await.unwrap();
    f.orchestrator
        .ready_to_accept(&f.run, &task, f.lead.id)
        .await;
    assert!(
        accept_notices(&f)
            .await
            .last()
            .is_some_and(|n| n.contains("waits for your acceptance"))
    );

    f.orchestrator
        .complete(&f.worker, f.task.id, "wrote again".into())
        .await
        .unwrap();
    f.settled().await;

    // The old notice was settled by the new report, and the check's own result came after it.
    let notices = accept_notices(&f).await;
    let settled = notices
        .iter()
        .position(|n| n.contains("reported again"))
        .expect("settled");
    assert!(
        notices[settled + 1..]
            .iter()
            .all(|n| !n.contains("#a waits") || n.contains("wrote again")),
        "{notices:?}"
    );
}

/// Sends the task back the way a reviewer asking for a change does, with one blocking finding.
async fn ask_for_a_change(f: &Fixture, reviewer: &Agent, commit: &str) -> Result<(), CoreError> {
    use crate::review::Submission;
    let finding = crate::review::FindingInput {
        id: None,
        severity: crossagents_core::model::ReviewSeverity::P1,
        confidence: 0.9,
        file: None,
        line: None,
        title: "fix it".into(),
        detail: None,
        blocking: None,
        basis: None,
        verify: None,
    };
    f.orchestrator
        .review(
            reviewer,
            f.task.id,
            Submission {
                approve: false,
                notes: "changes please".into(),
                findings: vec![finding.into_finding()],
                verdict: None,
                reviewed_sha: Some(commit.into()),
                review_attempt: 1,
            },
        )
        .await
}

// ---------------------------------------------------------------------------------------
// 11. Rework over the context threshold opens a new session of the same worker
//

/// A delivered task with the facts a new session must get: what the worker reported, the
/// files it changed, an interface of the spec and a decision from an earlier rework.
async fn delivered_with_history(f: &Fixture) {
    *f.ws.changed.lock().await = vec!["src/a.rs".into(), "tests/a.rs".into()];
    let mut task = f.task().await;
    task.spec.interfaces = vec!["fn a() -> u8".into()];
    task.report.summary = Some("wrote a, returns 3".into());
    task.report.rework = vec!["keep the old name `a`".into()];
    f.store.update_task(&task).await.unwrap();
}

/// What the bus carried of `task.rework_session`, as (context, threshold).
fn rework_sessions(
    events: &mut tokio::sync::broadcast::Receiver<crossagents_core::Event>,
) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let crossagents_core::EventKind::TaskReworkSession {
            context_tokens,
            threshold,
            ..
        } = event.kind
        {
            out.push((context_tokens, threshold));
        }
    }
    out
}

#[tokio::test]
async fn a_change_request_over_the_threshold_opens_a_new_session_with_the_work_so_far() {
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    delivered_with_history(&f).await;
    in_review(&f, &reviewer, 1, "c0ffee1").await;
    f.orchestrator.record_context(f.worker.id, 280_000);
    let mut events = f.orchestrator.bus.subscribe();

    ask_for_a_change(&f, &reviewer, "c0ffee1").await.unwrap();
    f.orchestrator.drain_relays().await;

    // The same agent, a new model session.
    assert_eq!(*f.host.renewed.lock().await, vec![f.worker.id]);
    let after = f.task().await;
    assert_eq!(after.assignee, Some(f.worker.id), "{after:?}");
    assert_eq!(after.status, TaskStatus::Running, "{after:?}");
    let sent = f.host.delivered_to(f.worker.id).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let opening = &sent[0];
    for part in [
        // The task.
        "Task #a",
        "do a",
        "fn a() -> u8",
        // The work so far, from the hub's records.
        "new session:",
        "280000 tokens",
        "Files you changed so far",
        "src/a.rs",
        "tests/a.rs",
        "What you reported when you delivered it: wrote a, returns 3",
        "Decided since (keep to it)",
        "keep the old name `a`",
        // Why it came back: the review's notes and findings, and the rework footer.
        "Why it came back:",
        "changes please",
        "fix it",
        "rework of task #a",
        "attempt: 2",
    ] {
        assert!(
            opening.contains(part),
            "{part:?} is missing from:\n{opening}"
        );
    }
    // This round's notes are why it came back, not an earlier decision.
    assert_eq!(opening.matches("changes please").count(), 1, "{opening}");
    // Recorded with the context it had; the lead hears nothing more than before.
    assert_eq!(rework_sessions(&mut events), vec![(280_000, 150_000)]);
    let told = f.host.notices.lock().await.clone();
    assert!(
        !told.iter().any(|n| n.contains("session")),
        "no notice for the new session: {told:?}"
    );
}

#[tokio::test]
async fn a_change_request_under_the_threshold_stays_in_the_session() {
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    delivered_with_history(&f).await;
    in_review(&f, &reviewer, 1, "c0ffee1").await;
    f.orchestrator.record_context(f.worker.id, 120_000);
    let mut events = f.orchestrator.bus.subscribe();

    ask_for_a_change(&f, &reviewer, "c0ffee1").await.unwrap();
    f.orchestrator.drain_relays().await;

    assert!(f.host.renewed.lock().await.is_empty());
    let sent = f.host.delivered_to(f.worker.id).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].starts_with("changes please"), "{}", sent[0]);
    assert!(!sent[0].contains("new session:"), "{}", sent[0]);
    assert!(rework_sessions(&mut events).is_empty());
}

#[tokio::test]
async fn a_change_request_without_a_known_context_stays_in_the_session() {
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    delivered_with_history(&f).await;
    in_review(&f, &reviewer, 1, "c0ffee1").await;
    // No usage reported for the worker since the hub started.
    let mut events = f.orchestrator.bus.subscribe();

    ask_for_a_change(&f, &reviewer, "c0ffee1").await.unwrap();
    f.orchestrator.drain_relays().await;

    assert!(f.host.renewed.lock().await.is_empty());
    let sent = f.host.delivered_to(f.worker.id).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(!sent[0].contains("new session:"), "{}", sent[0]);
    assert!(rework_sessions(&mut events).is_empty());
}

#[tokio::test]
async fn a_threshold_of_zero_never_opens_a_new_session() {
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    let mut run = f.run().await;
    run.config.policy.rework_new_session_tokens = Some(0);
    f.store.update_run(&run).await.unwrap();
    in_review(&f, &reviewer, 1, "c0ffee1").await;
    f.orchestrator.record_context(f.worker.id, 900_000);

    ask_for_a_change(&f, &reviewer, "c0ffee1").await.unwrap();
    f.orchestrator.drain_relays().await;

    assert!(f.host.renewed.lock().await.is_empty());
    let sent = f.host.delivered_to(f.worker.id).await;
    assert!(!sent[0].contains("new session:"), "{}", sent[0]);
}

#[tokio::test]
async fn failed_checks_over_the_threshold_open_a_new_session_with_the_check() {
    let f = Fixture::with_checks(&["cargo test -p a"], vec![false]).await;
    delivered_with_history(&f).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.report.interrupted = true;
    f.store.update_task(&task).await.unwrap();
    f.orchestrator.record_context(f.worker.id, 310_000);
    let mut events = f.orchestrator.bus.subscribe();

    f.orchestrator
        .task_verify(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap();
    let after = f.settled().await;
    // The verification holds the run lock until it has queued all its relays.
    drop(f.orchestrator.lock(f.run.id).await);
    f.orchestrator.drain_relays().await;

    assert_eq!(after.status, TaskStatus::Running, "{after:?}");
    assert_eq!(*f.host.renewed.lock().await, vec![f.worker.id]);
    let sent = f.host.delivered_to(f.worker.id).await;
    let opening = sent.last().unwrap();
    for part in [
        "new session:",
        "src/a.rs",
        "What you reported when you delivered it: wrote a, returns 3",
        "keep the old name `a`",
        "The checks did not pass",
        "$ cargo test -p a",
    ] {
        assert!(
            opening.contains(part),
            "{part:?} is missing from:\n{opening}"
        );
    }
    assert_eq!(rework_sessions(&mut events), vec![(310_000, 150_000)]);
}

#[tokio::test]
async fn the_leads_send_back_opens_a_new_session_too() {
    // The lead's task_rework.
    let f = Fixture::new(&[]).await;
    delivered_with_history(&f).await;
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    f.store.update_task(&task).await.unwrap();
    f.orchestrator.record_context(f.worker.id, 200_000);
    f.orchestrator
        .task_rework(&f.lead, json!({ "task": "a", "notes": "rename it to b" }))
        .await
        .unwrap();
    f.orchestrator.drain_relays().await;
    assert_eq!(*f.host.renewed.lock().await, vec![f.worker.id]);
    let opening = f.host.delivered_to(f.worker.id).await.pop().unwrap();
    assert!(opening.contains("new session:"), "{opening}");
    assert!(opening.contains("keep the old name `a`"), "{opening}");
    assert_eq!(opening.matches("rename it to b").count(), 1, "{opening}");
}

#[tokio::test]
async fn a_required_review_that_never_opened_cannot_be_accepted_plainly() {
    let f = Fixture::new(&["cargo test"]).await;
    let reviewer = agent("critic", f._home.path());
    let mut task = f.task().await;
    task.status = TaskStatus::Passed;
    task.reviewer_template = Some(reviewer.id);
    task.report.verified_sha = Some("1111111".into());
    task.report.checks = vec![crate::verify::test_check(
        "cargo test".into(),
        0,
        String::new(),
    )];
    task.record_verification_receipt(
        "1111111".into(),
        task.spec.acceptance.clone(),
        Some(reviewer.id),
    );
    f.store.update_task(&task).await.unwrap();
    *f.ws.head.lock().await = Some("1111111".into());
    let err = f
        .orchestrator
        .task_accept(&f.lead, json!({ "task": "a" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("its review did not approve this commit"),
        "{err}"
    );
    assert!(f.ws.merged().await.is_empty());
}

#[tokio::test]
async fn a_delayed_review_brief_cannot_follow_its_reviewer_to_another_segment() {
    let f = Fixture::new(&[]).await;
    let reviewer = agent("critic", f._home.path());
    in_review(&f, &reviewer, 1, "abc").await;
    let first = f.task().await;
    let mut next = first.clone();
    next.report.review_attempt = 2;
    next.report.review_workspace = Some(
        crate::workspace::ReviewWorkspace::new(
            &f.orchestrator.review_root(&f.run),
            &next,
            2,
            "abc".into(),
        )
        .path,
    );
    f.store.update_task(&next).await.unwrap();
    f.orchestrator
        .relay_review(&first, reviewer.id, f.lead.id, "old brief".into());
    f.orchestrator.drain_relays().await;
    assert!(f.host.delivered_to(reviewer.id).await.is_empty());
}
