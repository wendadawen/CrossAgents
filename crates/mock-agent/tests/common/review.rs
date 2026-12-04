//! Reusable review team, native checkout fixture, recovery and verdict helpers.
use super::git::remove_released_worktree;
use super::{TestHub, Watcher, add_team, call, crossagents_bin, git_repo, host::stop_hosted_hub};
use crossagents_core::{
    Agent, AgentId, AgentStatus, EventKind, MessageId, RunId, StopReason, Store, Task, TaskStatus,
};
use crossagents_hub::HubConfig;
use crossagents_store_sqlite::SqliteStore;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The native CLI runs in a real runtime host, and its conversation survives the
/// process being stopped. Its resume must find the original session on disk in the
/// same checkout, even when the checkout itself was recreated.
pub fn reviewer_fixture(config: &mut HubConfig) {
    let sessions = config.paths.home.join("review-sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    super::native::claude_with(&["--mock-sessions", sessions.to_str().unwrap()])(config);
    config.runtime_host = Some(vec![crossagents_bin().display().to_string(), "runtime-host".into()]);
}

#[derive(Clone, Copy)]
pub enum ReviewerDriver {
    Mock,
    Native,
}

/// Start the real Hub with the usual planner, worker and a separate reviewer.
pub async fn team(
    driver: ReviewerDriver,
) -> (tempfile::TempDir, TestHub, AgentId, AgentId, AgentId, Watcher) {
    let repo = git_repo();
    let t = if matches!(driver, ReviewerDriver::Native) {
        TestHub::start_with(reviewer_fixture).await
    } else {
        TestHub::start().await
    };
    let (boss, coder) = add_team(&t, repo.path()).await;
    let reviewer = if matches!(driver, ReviewerDriver::Native) {
        let response = t.post_expect("/v1/team-agents", json!({
            "name": "critic", "plugin": "native", "model": "mock-native", "cwd": repo.path()
        }), 201).await;
        response.json::<Agent>().await.unwrap()
    } else {
        t.add_team_agent_in("critic", Some("opus"), repo.path()).await
    };
    let watch = t.watch().await;
    (repo, t, boss, coder, reviewer.id, watch)
}

/// Start a review through the issuer's real MCP tool.
pub async fn request_review(
    t: &TestHub,
    lead: &Agent,
    key: &str,
    reviewer: AgentId,
    fresh: Option<bool>,
) {
    let mut args = json!({"task": key, "reviewer": reviewer});
    if let Some(fresh) = fresh {
        args["fresh"] = json!(fresh);
    }
    t.execute_tool(lead, "review_request", args).await.unwrap();
}

pub async fn task(t: &TestHub, run: RunId) -> Task {
    t.tasks(run).await.remove(0)
}

pub async fn review_ready(
    t: &TestHub,
    run: RunId,
    reviewer: AgentId,
    file: &str,
    contents: &str,
    after: u64,
) -> (Task, PathBuf) {
    let ready = tokio::time::timeout(super::wait_limit(), async {
        loop {
            let task = task(t, run).await;
            let agent = t.agent(reviewer).await;
            if task.status == TaskStatus::Reviewing
                && task.reviewer_session.is_some()
                && let Some(path) = task.report.review_workspace.clone()
                && agent.cwd == path
                && agent.status == AgentStatus::Idle
                && std::fs::read_to_string(path.join(file)).is_ok_and(|text| text == contents)
            {
                // An idle snapshot between the brief and its automatic verdict reminder
                // is not a quiet reviewer. Wait for the *actual* reminder turn to end,
                // so the next explicit prompt cannot overlap it or be steered into it.
                let events = t.events(&format!("since={after}&follow=false")).await;
                let reminder = events.iter().find_map(|event| match &event.kind {
                    EventKind::AgentInput { id, message_id, text, .. }
                        if *id == reviewer && text.contains("ended without a verdict, and the review is still yours")
                        && text.contains(&format!("review_attempt: {}", task.report.review_attempt)) => Some(*message_id),
                    _ => None,
                });
                if reminder.is_some_and(|message| events.iter().any(|event| matches!(event.kind,
                    EventKind::AgentTurnCompleted { id, message_id, stop_reason: StopReason::EndTurn }
                        if id == reviewer && message_id == message
                ))) {
                    let session = task.reviewer_session.as_deref().unwrap();
                    assert!(crossagents_drivers::host::records(&t.paths.runtimes()).iter().any(|host|
                        !host.exited && host.owner.ends_with(&format!(":{session}"))
                    ), "reviewer session {session} has no live runtime host");
                    return (task, path);
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    match ready {
        Ok(review) => review,
        Err(_) => {
            let task = task(t, run).await;
            let agent = t.agent(reviewer).await;
            let events = t.hub.bus.store().agent_events(reviewer, after, 500).await.unwrap();
            panic!(
                "review attempt {} never completed its brief and reminder in its independent checkout; task {:?}, agent {:?} at {}, events {:?}",
                task.report.review_attempt, task.status, agent.status, agent.cwd.display(), super::types(&events)
            );
        }
    }
}

pub async fn send_and_finish(t: &TestHub, agent: AgentId, text: &str) -> String {
    let mut w = t.watch().await;
    let message: MessageId = t.send(agent, text).await["message_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let completed = w.until(&format!("fixture completed turn {message}: {text}"), |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { id, message_id, .. }
            if id == agent && message_id == message)
    })
    .await;
    assert!(matches!(completed.kind, EventKind::AgentTurnCompleted { stop_reason: StopReason::EndTurn, .. }), "{completed:?}");
    w.seen.iter().filter_map(|event| match &event.kind {
        EventKind::AgentOutput { id, text, .. } if *id == agent => Some(text.as_str()),
        _ => None,
    }).collect()
}

pub fn verdict(task: &Task, attempt: u32, notes: &str) -> String {
    call(
        "review_submit",
        json!({
            "task_id": task.id,
            "reviewed_sha": task.report.verified_sha,
            "review_attempt": attempt,
            "approve": true,
            "notes": notes,
        }),
    )
}

pub async fn restart_hub(
    t: TestHub,
    reviewer: AgentId,
    repo: &Path,
    missing: Option<&Path>,
) -> TestHub {
    let paths = t.paths.clone();
    // A normal hosted Hub shutdown deliberately leaves the CLI process behind. These
    // fault windows require a cold restart: stop it and wait for host exit first.
    let home = stop_hosted_hub(t).await;
    // Shutdown closes the Hub's pool. Inject the durable crash state offline through
    // an independent connection, then close it before the new Hub recovers the review.
    let store = SqliteStore::open(&paths.db()).await.unwrap();
    store.update_agent_cwd(reviewer, repo).await.unwrap();
    store.close().await;
    if let Some(path) = missing {
        remove_released_worktree(repo, path).await;
    }
    TestHub::start_in(home, reviewer_fixture).await
}
