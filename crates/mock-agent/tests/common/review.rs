//! Reusable native review checkout fixture, recovery and verdict helpers.
use super::git::text as git;
use super::native::claude as reviewer_plugin;
use super::{TestHub, call, crossagents_bin, mock_plugins};
use crossagents_core::{AgentId, AgentStatus, EventKind, MessageId, RunId, Store, Task, TaskStatus};
use crossagents_hub::HubConfig;
use crossagents_store_sqlite::SqliteStore;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub async fn task(t: &TestHub, run: RunId) -> Task {
    t.tasks(run).await.remove(0)
}

pub async fn review_ready(
    t: &TestHub,
    run: RunId,
    reviewer: AgentId,
    file: &str,
    contents: &str,
) -> (Task, PathBuf) {
    tokio::time::timeout(super::wait_limit(), async {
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
                return (task, path);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("reviewer never reached its independent checkout")
}

pub async fn send_and_finish(t: &TestHub, agent: AgentId, text: &str) {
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
    mut t: TestHub,
    reviewer: AgentId,
    repo: &Path,
    missing: Option<&Path>,
) -> TestHub {
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    // Shutdown closes the Hub's pool. Inject the durable crash state offline through
    // an independent connection, then close it before the new Hub recovers the review.
    let store = SqliteStore::open(&t.paths.db()).await.unwrap();
    store.update_agent_cwd(reviewer, repo).await.unwrap();
    store.close().await;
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
