//! Review execution uses a detached checkout of the verified worker commit, including after
//! a Hub restart. All writes, commits and verdicts below come from the real mock agent process.
mod common;

use common::{call, model_call, task_is, until_gone};
use common::git::{assert_failure, text as git};
use common::host::{PanicHostCleanup, stop_hosted_hub};
use common::review::{
    ReviewerDriver, request_review, restart_hub, review_ready, send_and_finish, task, team, verdict,
};
use crossagents_core::{RunId, TaskStatus};
use serde_json::{Value, json};

#[tokio::test]
async fn review_edits_and_commits_stay_private_through_restart_and_acceptance() {
    // Native transcripts are vendor state, independent of the Hub home and review worktrees.
    let session_dir = tempfile::tempdir().unwrap();
    let sessions = session_dir.path();
    let (repo, mut t, boss, coder, reviewer, mut w) = team(ReviewerDriver::Native(sessions)).await;
    let _cleanup = PanicHostCleanup::new(t.paths.runtimes());
    let worker_goal = format!(
        "[write#mock-haiku worker.txt=delivered] {} [write#mock-native worker.txt=review only] [session]",
        model_call(
            "mock-haiku", "task_complete",
            json!({"task_id": "{task_id}", "summary": "done"}),
        )
    );
    let request = call(
        "plan_submit",
        json!({"tasks": [{
            "key": "a", "title": "a", "spec": {
                "goal": worker_goal,
                "acceptance": ["git grep -q delivered -- worker.txt"]
            }
        }]}),
    );
    let run: Value = t.post_json_expect(
            "/v1/works",
            json!({
                "request": request, "planner": boss, "worker": coder,
                "auto_approve": true, "team": [coder, reviewer]
            }), 201).await;
    let run: RunId = run["id"].as_str().unwrap().parse().unwrap();
    w.until("worker verified", task_is("a", TaskStatus::Passed))
        .await;
    let branch = t.run(run).await.branch;
    let before = git(repo.path(), &["rev-parse", &branch]);
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    let ask = call("review_request", json!({"task": "a", "reviewer": reviewer}));
    common::lead_accepts_when_waiting(&t, &mut w, boss, "a", &ask).await;
    let (first, review) = review_ready(&t, sessions, run, reviewer, "worker.txt", "review only", after).await;
    let worker = first.worktree.clone().unwrap();
    let verified = first.report.verified_sha.as_deref().unwrap();
    assert_ne!(review, worker);
    assert_eq!(first.report.review_attempt, 1);
    assert_eq!(first.report.reviewed_sha.as_deref(), Some(verified));
    assert_eq!(git(&review, &["rev-parse", "HEAD"]), verified);
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert_failure(&review, &["symbolic-ref", "-q", "HEAD"]);
    assert_eq!(
        std::fs::read_to_string(worker.join("worker.txt")).unwrap(),
        "delivered"
    );

    send_and_finish(&t, sessions, reviewer, "[write review-only.txt=scratch] [remember review-private-session]").await;
    let output = send_and_finish(&t, sessions, reviewer, "[pid] [commit review scratch]").await;
    assert!(output.contains("committed review scratch"), "{output}");
    send_and_finish(&t, sessions, reviewer, "[write review-dirty.txt=uncommitted]").await;
    let scratch = git(&review, &["rev-parse", "HEAD"]);
    assert_ne!(scratch, verified);
    assert_eq!(git(&review, &["rev-parse", "HEAD^"]), verified);
    assert_eq!(git(&review, &["show", "HEAD:review-only.txt"]), "scratch");
    assert!(review.join("review-dirty.txt").exists());
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert_eq!(git(&worker, &["status", "--porcelain"]), "");
    assert_eq!(git(repo.path(), &["rev-parse", &branch]), before);

    // Simulate a durable placement out of sync with its recorded segment when the Hub
    // comes back. The real resumed reviewer must rejoin the same checkout and session.
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    t = restart_hub(t, sessions, reviewer, repo.path(), None).await;
    let (resumed, resumed_dir) = review_ready(&t, sessions, run, reviewer, "worker.txt", "review only", after).await;
    assert_eq!(resumed_dir, review);
    assert_eq!(resumed.reviewer_session, first.reviewer_session);
    assert_eq!(resumed.report.review_attempt, 1);
    assert_eq!(git(&review, &["rev-parse", "HEAD"]), scratch);
    assert!(review.join("review-dirty.txt").exists());
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert_eq!(git(repo.path(), &["rev-parse", &branch]), before);
    let output = send_and_finish(&t, sessions, reviewer, "[session] [recall] [write after-restart.txt=private]").await;
    assert!(output.contains(&format!("session={} (resumed)", first.reviewer_session.as_deref().unwrap())), "{output}");
    assert!(output.contains("recall=review-private-session "), "{output}");
    assert!(review.join("after-restart.txt").exists());
    assert!(!worker.join("after-restart.txt").exists());
    assert!(!repo.path().join("after-restart.txt").exists());

    send_and_finish(&t, sessions, reviewer, &verdict(&resumed, 1, "first approval")).await;
    assert_eq!(
        task(&t, run).await.report.review.as_deref(),
        Some("first approval")
    );
    until_gone(&review).await;
    assert!(
        worker.exists(),
        "the worker's checkout is still required for acceptance"
    );

    // An explicit second review of the same verified SHA gets a fresh checkout. A late
    // verdict from the first round cannot affect this round even while its reviewer is active.
    let lead = t.agent(boss).await;
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    request_review(&t, &lead, "a", reviewer, None).await;
    let (second, second_dir) = review_ready(&t, sessions, run, reviewer, "worker.txt", "review only", after).await;
    assert_ne!(second_dir, resumed_dir);
    assert_eq!(second.report.review_attempt, 2);
    assert_eq!(git(&second_dir, &["rev-parse", "HEAD"]), verified);
    assert!(!second_dir.join("review-only.txt").exists());

    // Even when the checkout is lost during a shutdown, recovery recreates the
    // exact verified commit for the same attempt before sending the brief.
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    t = restart_hub(t, sessions, reviewer, repo.path(), Some(&second_dir)).await;
    let (recovered, recovered_dir) = review_ready(&t, sessions, run, reviewer, "worker.txt", "review only", after).await;
    assert_eq!(recovered_dir, second_dir);
    assert_eq!(recovered.report.review_attempt, 2);
    assert_eq!(recovered.reviewer_session, second.reviewer_session);
    assert_eq!(git(&second_dir, &["rev-parse", "HEAD"]), verified);
    let output = send_and_finish(&t, sessions, reviewer, &format!("[session] {}", verdict(&recovered, 1, "stale approval"))).await;
    assert!(output.contains(&format!("session={} (resumed)", second.reviewer_session.as_deref().unwrap())), "{output}");
    let pending = task(&t, run).await;
    assert_eq!(pending.status, TaskStatus::Reviewing);
    assert!(pending.report.verdict.is_none());
    // Ending an open review also discards its checkout. The verified worker tree
    // remains intact and a replacement review advances the attempt counter.
    t.hub
        .orchestrator
        .interrupt_execution(reviewer)
        .await
        .unwrap();
    until_gone(&second_dir).await;
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert_eq!(task(&t, run).await.status, TaskStatus::Passed);
    let lead = t.agent(boss).await;
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    request_review(&t, &lead, "a", reviewer, None).await;
    let (third, third_dir) = review_ready(&t, sessions, run, reviewer, "worker.txt", "review only", after).await;
    assert_eq!(third.report.review_attempt, 3);
    assert_ne!(third_dir, second_dir);
    send_and_finish(&t, sessions, reviewer, &verdict(&third, 2, "interrupted round")).await;
    assert_eq!(task(&t, run).await.status, TaskStatus::Reviewing);
    send_and_finish(&t, sessions, reviewer, &verdict(&third, 3, "current approval")).await;
    assert_eq!(
        task(&t, run).await.report.review.as_deref(),
        Some("current approval")
    );
    until_gone(&third_dir).await;

    let mut w = t.watch().await;
    let lead = t.agent(boss).await;
    let result = t
        .execute_tool(&lead, "task_accept", json!({"task": "a"}))
        .await
        .unwrap();
    assert_eq!(result["as"], "verified");
    assert_eq!(result["merged_sha"], verified);
    w.until(
        "worker's verified commit merged",
        task_is("a", TaskStatus::Merged),
    )
    .await;
    assert_eq!(
        git(repo.path(), &["merge-base", &branch, verified]),
        verified
    );
    assert_failure(repo.path(), &["merge-base", "--is-ancestor", &scratch, &branch]);
    assert_eq!(
        git(repo.path(), &["show", &format!("{branch}:worker.txt")]),
        "delivered"
    );
    assert_failure(repo.path(), &["cat-file", "-e", &format!("{branch}:review-only.txt")]);
    assert_failure(repo.path(), &["cat-file", "-e", &format!("{branch}:review-dirty.txt")]);
    until_gone(&worker).await;
    stop_hosted_hub(t).await;
}
