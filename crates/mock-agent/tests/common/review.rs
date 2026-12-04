//! Reusable review team, native checkout fixture, recovery and verdict helpers.
use super::git::remove_released_worktree;
use super::{
    MOCK_AGENT, TestHub, Watcher, add_team, call, crossagents_bin, git_repo, host::stop_hosted_hub,
};
use crossagents_core::{
    Agent, AgentId, AgentStatus, EventKind, MessageId, RunId, StopReason, Store, Task, TaskStatus,
};
use crossagents_drivers::host::{self, HostRecord};
use crossagents_hub::HubConfig;
use crossagents_store_sqlite::SqliteStore;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The native CLI runs in a real runtime host, and its conversation survives the
/// process being stopped. Its resume must find the original session on disk in the
/// same checkout, even when the checkout itself was recreated.
fn reviewer_fixture(config: &mut HubConfig, sessions: &Path) {
    // Vendor state belongs outside Hub home: on first startup its data-format check
    // moves preexisting, unversioned data into a sibling backup directory.
    assert!(sessions.is_absolute() && sessions.is_dir(), "session storage must exist and survive a cwd change");
    assert!(!sessions.starts_with(&config.paths.home), "native state must survive Hub initialization");
    assert!(Path::new(MOCK_AGENT).is_file(), "missing native fixture: {MOCK_AGENT}");
    super::native::claude_with(&["--mock-sessions", sessions.to_str().unwrap()])(config);
    let host = crossagents_bin();
    assert!(host.is_file(), "missing runtime host: {}", host.display());
    config.runtime_host = Some(vec![host.display().to_string(), "runtime-host".into()]);
}

#[derive(Clone, Copy)]
pub enum ReviewerDriver<'a> {
    Mock,
    Native(&'a Path),
}

/// Start the real Hub with the usual planner, worker and a separate reviewer.
pub async fn team(
    driver: ReviewerDriver<'_>,
) -> (tempfile::TempDir, TestHub, AgentId, AgentId, AgentId, Watcher) {
    let repo = git_repo();
    let t = if let ReviewerDriver::Native(sessions) = driver {
        TestHub::start_with(|config| reviewer_fixture(config, sessions)).await
    } else {
        TestHub::start().await
    };
    let (boss, coder) = add_team(&t, repo.path()).await;
    let reviewer = if matches!(driver, ReviewerDriver::Native(_)) {
        let response = t.post_expect("/v1/team-agents", json!({
            "name": "critic", "plugin": "native", "model": "mock-native", "cwd": repo.path(),
            // This native CLI is a local protocol fixture. Its startup must not probe the
            // Anthropic API through whatever proxy happens to be present on the CI runner.
            "config": {"proxy": "direct"}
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
    sessions: &Path,
    run: RunId,
    reviewer: AgentId,
    file: &str,
    contents: &str,
    after: u64,
) -> (Task, PathBuf) {
    let mut hosts = BTreeMap::new();
    let ready = tokio::time::timeout(super::wait_limit(), async {
        loop {
            let task = task(t, run).await;
            let agent = t.agent(reviewer).await;
            for record in host::records(&t.paths.runtimes()) {
                hosts.insert(record.id.clone(), record);
            }
            if agent.status == AgentStatus::Error {
                return None;
            }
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
                    let new = format!("session={session} (new)");
                    let resumed = format!("session={session} (resumed)");
                    assert!(events.iter().any(|event| matches!(&event.kind,
                        EventKind::AgentOutput { id, text, .. } if *id == reviewer
                            && (text.contains(&new) || text.contains(&resumed))
                    )), "native CLI did not report the review session {session}");
                    assert!(host::records(&t.paths.runtimes()).iter().any(|host|
                        !host.exited && host.owner == format!("claude-native:claude:{session}")
                    ), "reviewer session {session} has no live runtime host");
                    // stream-json writes --mock-sessions DIR/<--session-id or --resume>.json
                    // before initialize, and completes turn writes before emitting result.
                    let kept = sessions.join(format!("{session}.json"));
                    let contents = match std::fs::read_to_string(&kept) {
                        Ok(contents) => contents,
                        Err(err) => {
                            review_diagnostics(t, sessions, &agent, after, &hosts).await;
                            panic!("native session {} was not persisted: {err}", kept.display());
                        }
                    };
                    let saved: serde_json::Value = serde_json::from_str(&contents).unwrap();
                    let cwd = std::fs::canonicalize(&path).unwrap();
                    assert_eq!(saved["cwd"].as_str(), cwd.to_str(), "native session {session}: {saved}");
                    return Some((task, path));
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    match ready {
        Ok(Some(review)) => review,
        Ok(None) | Err(_) => {
            let task = task(t, run).await;
            let agent = t.agent(reviewer).await;
            review_failure(t, sessions, &task, &agent, after, &hosts).await;
        }
    }
}

/// Report the actual persisted driver error (including its stderr tail), not just the
/// event's type. Retain host observations across polling because an exited host's record
/// may have been removed by the time the review claim is returned to its home checkout.
async fn review_failure(
    t: &TestHub,
    sessions: &Path,
    task: &Task,
    agent: &Agent,
    after: u64,
    hosts: &BTreeMap<String, HostRecord>,
) -> ! {
    eprintln!("review task {task:#?}");
    review_diagnostics(t, sessions, agent, after, hosts).await;
    panic!("review attempt {} never completed its brief and reminder in its independent checkout; task {:?}, agent {:?} at {}", task.report.review_attempt, task.status, agent.status, agent.cwd.display());
}

async fn review_diagnostics(
    t: &TestHub,
    sessions: &Path,
    agent: &Agent,
    after: u64,
    hosts: &BTreeMap<String, HostRecord>,
) {
    let events = t.hub.bus.store().agent_events(agent.id, after, 500).await;
    let mut hosts = hosts.clone();
    for record in host::records(&t.paths.runtimes()) {
        hosts.insert(record.id.clone(), record);
    }
    eprintln!(
        "native reviewer {agent:#?}\nstored reviewer events (including agent.error and driver stderr): {events:#?}"
    );
    eprintln!(
        "native CLI: {MOCK_AGENT} stream-json --mock-sessions {}\nruntime host: {} runtime-host",
        sessions.display(), crossagents_bin().display()
    );
    if let Ok(entries) = std::fs::read_dir(sessions) {
        for entry in entries.flatten() {
            eprintln!("persisted native session {}: {:?}", entry.path().display(), std::fs::read_to_string(entry.path()));
        }
    }
    for record in hosts.values() {
        // The loopback authentication token is irrelevant to failure diagnosis.
        eprintln!(
            "host {} ({}) pid {} child {:?} exited={} error={:?}",
            record.id, record.owner, record.host_pid, record.child_pid, record.exited, record.error
        );
    }
    if hosts.is_empty() {
        eprintln!("no runtime host record was observed");
    } else {
        match SqliteStore::open(&t.paths.db()).await {
            Ok(store) => {
                for record in hosts.values() {
                    let source = super::host::source(record);
                    eprintln!(
                        "host {} receipts: {:#?}\nunknown boundaries: {:#?}",
                        record.id,
                        store.host_delivery_receipts(&source).await,
                        store.host_unknown_boundaries(&source).await
                    );
                }
                store.close().await;
            }
            Err(err) => eprintln!("could not open receipt journal: {err}"),
        }
    }
}

pub async fn send_and_finish(t: &TestHub, sessions: &Path, agent: AgentId, text: &str) -> String {
    let after = t.hub.bus.store().latest_event_seq().await.unwrap();
    let hosts = host::records(&t.paths.runtimes()).into_iter().map(|record| (record.id.clone(), record)).collect();
    let message: MessageId = t.send(agent, text).await["message_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let completed = tokio::time::timeout(super::wait_limit(), async {
        loop {
            let events = t.hub.bus.store().agent_events(agent, after, 500).await.unwrap();
            if events.iter().any(|event| matches!(event.kind, EventKind::AgentError { id, .. } if id == agent)) {
                return None;
            }
            if let Some(stop) = events.iter().find_map(|event| match event.kind {
                EventKind::AgentTurnCompleted { id, message_id, stop_reason } if id == agent && message_id == message => Some(stop_reason),
                _ => None,
            }) {
                return (stop == StopReason::EndTurn).then_some(events);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await;
    match completed {
        Ok(Some(events)) => events.iter().filter_map(|event| match &event.kind {
            EventKind::AgentOutput { id, text, .. } if *id == agent => Some(text.as_str()),
            _ => None,
        }).collect(),
        Ok(None) | Err(_) => {
            review_diagnostics(t, sessions, &t.agent(agent).await, after, &hosts).await;
            panic!("native fixture did not complete turn {message}: {text}");
        }
    }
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
    sessions: &Path,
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
    TestHub::start_in(home, |config| reviewer_fixture(config, sessions)).await
}
