//! Review execution uses a detached checkout of the verified worker commit, including after
//! a Hub restart. All writes, commits and verdicts below come from the real mock agent process.
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use common::{
    MOCK_AGENT, TestHub, call, crossagents_bin, git_repo, mock_plugins, task_is, until_gone,
};
use crossagents_core::{
    Agent, AgentId, AgentStatus, DriverKind, EventKind, MessageId, RunId, Task, TaskStatus,
};
use crossagents_hub::HubConfig;
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};

fn git_output(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_output(dir, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

async fn task(t: &TestHub, run: RunId) -> Task {
    t.hub.bus.store().list_tasks(run).await.unwrap().remove(0)
}

async fn review_ready(t: &TestHub, run: RunId, reviewer: AgentId) -> (Task, PathBuf) {
    tokio::time::timeout(common::wait_limit(), async {
        loop {
            let task = task(t, run).await;
            let agent = t.agent(reviewer).await;
            if task.status == TaskStatus::Reviewing
                && task.reviewer_session.is_some()
                && let Some(path) = task.report.review_workspace.clone()
                && agent.cwd == path
                && agent.status == AgentStatus::Idle
                && std::fs::read_to_string(path.join("worker.txt"))
                    .is_ok_and(|text| text == "review only")
            {
                return (task, path);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("reviewer never reached its independent checkout")
}

async fn send_and_finish(t: &TestHub, agent: AgentId, text: &str) {
    let mut w = t.watch().await;
    let message: MessageId = t.send(agent, text).await["message_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    w.until("fixture completed the requested turn", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { id, message_id, .. }
            if id == agent && message_id == message)
    })
    .await;
}

fn verdict(task: &Task, attempt: u32, notes: &str) -> String {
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

fn reviewer_plugin(config: &mut HubConfig) {
    config.plugins.insert(
        "native".into(),
        PluginConfig {
            driver: Some(DriverKind::ClaudeNative),
            native_command: vec![MOCK_AGENT.into(), "stream-json".into()],
            models: vec!["mock-native".into()],
            ..PluginConfig::default()
        },
    );
}

async fn restart_hub(
    mut t: TestHub,
    reviewer: AgentId,
    repo: &Path,
    missing: Option<&Path>,
) -> TestHub {
    let store = t.hub.bus.store().clone();
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    store.update_agent_cwd(reviewer, repo).await.unwrap();
    drop(store);
    if let Some(path) = missing {
        git(
            repo,
            &["worktree", "remove", "--force", path.to_str().unwrap()],
        );
    }
    let mut config = HubConfig::new(t.paths.clone(), 0);
    config.plugins = mock_plugins();
    reviewer_plugin(&mut config);
    config.mcp_command = Some(vec![crossagents_bin().display().to_string(), "mcp".into()]);
    t.hub = crossagents_hub::start(config).await.unwrap();
    t.base = format!("http://{}", t.hub.addr);
    t
}

#[tokio::test]
async fn review_edits_and_commits_stay_private_through_restart_and_acceptance() {
    let repo = git_repo();
    let mut t = TestHub::start_with(reviewer_plugin).await;
    let boss = t
        .add_team_agent_in("boss", Some("opus"), repo.path())
        .await
        .id;
    let coder = t
        .add_team_agent_in("coder", Some("haiku"), repo.path())
        .await
        .id;
    let response = t
        .post(
            "/v1/team-agents",
            json!({
                "name": "critic", "plugin": "native", "model": "mock-native", "cwd": repo.path()
            }),
        )
        .await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
    let reviewer: Agent = response.json().await.unwrap();
    let reviewer = reviewer.id;
    let mut w = t.watch().await;
    let worker_goal = format!(
        "[write#mock-haiku worker.txt=delivered] {} [write#mock-native worker.txt=review only]",
        call(
            "task_complete",
            json!({"task_id": "{task_id}", "summary": "done"})
        )
        .replacen("[call ", "[call#mock-haiku ", 1)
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
    let response = t
        .post(
            "/v1/works",
            json!({
                "request": request, "planner": boss, "worker": coder,
                "auto_approve": true, "team": [coder, reviewer]
            }),
        )
        .await;
    assert_eq!(response.status(), 201, "{}", response.text().await.unwrap());
    let run: Value = response.json().await.unwrap();
    let run: RunId = run["id"].as_str().unwrap().parse().unwrap();
    w.until("worker verified", task_is("a", TaskStatus::Passed))
        .await;
    let branch = t.hub.bus.store().get_run(run).await.unwrap().branch;
    let before = git(repo.path(), &["rev-parse", &branch]);
    let ask = call("review_request", json!({"task": "a", "reviewer": reviewer}));
    common::lead_accepts_when_waiting(&t, &mut w, boss, "a", &ask).await;
    let (first, review) = review_ready(&t, run, reviewer).await;
    let worker = first.worktree.clone().unwrap();
    let verified = first.report.verified_sha.as_deref().unwrap();
    assert_ne!(review, worker);
    assert_eq!(first.report.review_attempt, 1);
    assert_eq!(first.report.reviewed_sha.as_deref(), Some(verified));
    assert_eq!(git(&review, &["rev-parse", "HEAD"]), verified);
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert!(
        !git_output(&review, &["symbolic-ref", "-q", "HEAD"])
            .status
            .success()
    );
    assert_eq!(
        std::fs::read_to_string(worker.join("worker.txt")).unwrap(),
        "delivered"
    );

    send_and_finish(&t, reviewer, "[write review-only.txt=scratch] [commit review scratch] [write review-dirty.txt=uncommitted]").await;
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
    t = restart_hub(t, reviewer, repo.path(), None).await;
    let (resumed, resumed_dir) = review_ready(&t, run, reviewer).await;
    assert_eq!(resumed_dir, review);
    assert_eq!(resumed.reviewer_session, first.reviewer_session);
    assert_eq!(resumed.report.review_attempt, 1);
    assert_eq!(git(&review, &["rev-parse", "HEAD"]), scratch);
    assert!(review.join("review-dirty.txt").exists());
    assert_eq!(git(&worker, &["rev-parse", "HEAD"]), verified);
    assert_eq!(git(repo.path(), &["rev-parse", &branch]), before);
    send_and_finish(&t, reviewer, "[write after-restart.txt=private]").await;
    assert!(review.join("after-restart.txt").exists());
    assert!(!worker.join("after-restart.txt").exists());
    assert!(!repo.path().join("after-restart.txt").exists());

    send_and_finish(&t, reviewer, &verdict(&resumed, 1, "first approval")).await;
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
    t.hub
        .orchestrator
        .call_tool(
            &lead,
            "review_request",
            json!({
                "task": "a", "reviewer": reviewer
            }),
        )
        .await
        .unwrap();
    let (second, second_dir) = review_ready(&t, run, reviewer).await;
    assert_ne!(second_dir, resumed_dir);
    assert_eq!(second.report.review_attempt, 2);
    assert_eq!(git(&second_dir, &["rev-parse", "HEAD"]), verified);
    assert!(!second_dir.join("review-only.txt").exists());

    // Even when the checkout is lost during a shutdown, recovery recreates the
    // exact verified commit for the same attempt before sending the brief.
    t = restart_hub(t, reviewer, repo.path(), Some(&second_dir)).await;
    let (second, recovered_dir) = review_ready(&t, run, reviewer).await;
    assert_eq!(recovered_dir, second_dir);
    assert_eq!(second.report.review_attempt, 2);
    assert_eq!(git(&second_dir, &["rev-parse", "HEAD"]), verified);
    send_and_finish(&t, reviewer, &verdict(&second, 1, "stale approval")).await;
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
    t.hub
        .orchestrator
        .call_tool(
            &lead,
            "review_request",
            json!({
                "task": "a", "reviewer": reviewer
            }),
        )
        .await
        .unwrap();
    let (third, third_dir) = review_ready(&t, run, reviewer).await;
    assert_eq!(third.report.review_attempt, 3);
    assert_ne!(third_dir, second_dir);
    send_and_finish(&t, reviewer, &verdict(&third, 2, "interrupted round")).await;
    assert_eq!(task(&t, run).await.status, TaskStatus::Reviewing);
    send_and_finish(&t, reviewer, &verdict(&third, 3, "current approval")).await;
    assert_eq!(
        task(&t, run).await.report.review.as_deref(),
        Some("current approval")
    );
    until_gone(&third_dir).await;

    let mut w = t.watch().await;
    let lead = t.agent(boss).await;
    let result = t
        .hub
        .orchestrator
        .call_tool(&lead, "task_accept", json!({"task": "a"}))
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
    assert!(
        !git_output(
            repo.path(),
            &["merge-base", "--is-ancestor", &scratch, &branch]
        )
        .status
        .success()
    );
    assert_eq!(
        git(repo.path(), &["show", &format!("{branch}:worker.txt")]),
        "delivered"
    );
    assert!(
        !git_output(
            repo.path(),
            &["cat-file", "-e", &format!("{branch}:review-only.txt")]
        )
        .status
        .success()
    );
    assert!(
        !git_output(
            repo.path(),
            &["cat-file", "-e", &format!("{branch}:review-dirty.txt")]
        )
        .status
        .success()
    );
    until_gone(&worker).await;
}
