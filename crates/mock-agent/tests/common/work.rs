//! Real Git/Hub work fixtures and mock-agent plan directives shared by work tests.
use super::{TestHub, Watcher, call, git_repo, setup_team, task_is};
use crossagents_core::{AgentId, ClaimRole, EventKind, Run, Task, TaskStatus};
use serde_json::{Value, json};

/// The planner's step after a task is reported: accept it. Most tasks here have no checks, so
/// the accept is a forced one: it says why it takes the work unverified.
pub fn accept(key: &str) -> String {
    call(
        "task_accept",
        json!({ "task": key, "force": true, "reason": "no checks configured" }),
    )
}

/// After the last task: accept it, then close the run.
pub fn accept_last(key: &str) -> String {
    format!(
        "{} {}",
        accept(key),
        call("run_finish", json!({ "summary": "all done" }))
    )
}

/// A worker goal: run `directives`, then report done with `summary` (which the issuer reads).
pub fn goal(directives: &str, summary: &str) -> String {
    format!(
        "{directives} {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": summary })
        )
    )
}

/// The planner's request: submit `tasks` as the plan.
pub fn request(tasks: Value) -> String {
    format!(
        "Build it. {}",
        call("plan_submit", json!({ "tasks": tasks }))
    )
}

pub fn task(key: &str, goal: String, deps: &[&str]) -> Value {
    json!({
        "key": key,
        "title": format!("task {key}"),
        "spec": { "goal": goal },
        "depends_on": deps,
    })
}

/// Passes when `file` is tracked and contains `word` (works in cmd and sh alike).
pub fn has(file: &str, word: &str) -> String {
    format!("git grep -q {word} -- {file}")
}

pub async fn start_run(
    t: &TestHub,
    boss: crossagents_core::AgentId,
    coder: crossagents_core::AgentId,
    req: String,
    extra: Value,
) -> String {
    let mut body = json!({ "request": req, "planner": boss, "worker": coder });
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let run: Value = t.post_json_expect("/v1/works", body, 201).await;
    run["id"].as_str().unwrap().to_owned()
}

/// Starts a real one-task run. Both variants write the same file and report via MCP.
async fn writing_task(t: &TestHub, boss: AgentId, coder: AgentId, checked: bool) -> Run {
    let mut spec = json!({"goal": goal("[write a.txt=from the run]", "done")});
    if checked {
        spec["acceptance"] = json!([has("a.txt", "from")]);
    }
    let plan = json!([{ "key": "a", "title": "task a", "spec": spec }]);
    t.post_expect(
        "/v1/works",
        json!({
            "request": request(plan), "planner": boss, "worker": coder,
            "policy": {"plan_approval": "auto"}
        }),
        201,
    )
    .await
    .json()
    .await
    .unwrap()
}

/// A reported task accepted by the lead, with landing left to the person.
pub async fn merged_run(t: &TestHub, w: &mut Watcher, boss: AgentId, coder: AgentId) -> String {
    let run = writing_task(t, boss, coder, false).await;
    super::lead_accepts_when_waiting(t, w, boss, "a", &accept("a")).await;
    w.until("a merged", task_is("a", TaskStatus::Merged)).await;
    run.id.to_string()
}

/// A real Hub dispatches a worker and runs its acceptance command in the shell.
pub async fn verified_task(
    t: &TestHub,
    w: &mut Watcher,
    boss: AgentId,
    coder: AgentId,
) -> (Run, Task) {
    let run = writing_task(t, boss, coder, true).await;
    w.until("report ready", task_is("a", TaskStatus::Passed))
        .await;
    w.find(
        "worker's reporting turn ended",
        super::agent_completed(coder),
    )
    .await;
    let task = t.tasks(run.id).await.remove(0);
    assert!(task.report.checks.iter().all(|check| check.passed()));
    assert!(task.report.receipt.is_some(), "{task:?}");
    (run, task)
}

/// A fresh real repository, Hub, team and an SSE watcher installed before the work begins.
pub async fn fresh_team() -> (tempfile::TempDir, TestHub, AgentId, AgentId, Watcher) {
    let repo = git_repo();
    let (hub, lead, worker) = setup_team(repo.path()).await;
    let watch = hub.watch().await;
    (repo, hub, lead, worker, watch)
}

/// Stores a real work group for API and agent MCP tests that do not start a round yet.
pub async fn insert_group(
    t: &TestHub,
    title: &str,
    repo: std::path::PathBuf,
    lead: AgentId,
    team: Vec<AgentId>,
) -> crossagents_core::Work {
    let now = chrono::Utc::now();
    let work = crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: title.into(),
        repo,
        lead,
        team,
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    t.hub.bus.store().insert_work(&work).await.unwrap();
    work
}

/// Starts a run led by `boss` with no worker given; returns the run.
pub async fn start_lead(t: &TestHub, planner: crossagents_core::AgentId, request: String) -> Value {
    let resp = t
        .post_expect(
            "/v1/works",
            json!({ "request": request, "planner": planner }),
            201,
        )
        .await;
    resp.json().await.unwrap()
}

/// Starts a run whose lead works in the person's own directory.
pub async fn start_in_place(t: &TestHub, planner: &str, request: String) -> Value {
    let resp = t
        .post_expect(
            "/v1/works",
            json!({ "request": request, "planner": planner, "lead_place": "in_place" }),
            201,
        )
        .await;
    resp.json().await.unwrap()
}

pub async fn agent_json(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap()
}

/// Starts a run led by a fresh copy of `boss` (archived when the run lands).
pub async fn start_fresh(
    t: &TestHub,
    planner: crossagents_core::AgentId,
    request: String,
) -> Value {
    let resp = t
        .post_expect(
            "/v1/works",
            json!({ "request": request, "planner": planner, "fresh": true }),
            201,
        )
        .await;
    resp.json().await.unwrap()
}

pub async fn task_by_key(t: &TestHub, run: &Run, key: &str) -> Task {
    t.tasks(run.id)
        .await
        .into_iter()
        .find(|task| task.key == key)
        .unwrap()
}

pub fn complete_named_file(key: &str) -> String {
    goal(&format!("[write {key}.txt=done]"), &format!("wrote {key}"))
}

pub fn accept_verified(key: &str) -> String {
    call("task_accept", json!({"task": key}))
}

pub async fn assert_dispatch(t: &TestHub, run: &Run, key: &str, who: AgentId) {
    let task = task_by_key(t, run, key).await;
    assert_eq!(task.assignee, Some(who), "{task:?}");
    let card = task.handoffs.last().unwrap();
    assert_eq!(card.to, who);
    let events = t.events("").await;
    let topic = format!("task:{}:dispatch", task.id);
    let expected = format!("#{key} 交给 {}（", card.to_name);
    assert!(
        events.iter().any(|event| matches!(&event.kind,
            EventKind::NoticeRecorded { id, topic: recorded, line, .. }
                if *id == run.planner && *recorded == topic && line.starts_with(&expected)
        )),
        "{key} has no matching dispatch notice"
    );
    let seats: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::AgentSegmentStarted {
                id,
                task_id,
                role: ClaimRole::Worker,
                ..
            } if *task_id == task.id => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(seats, [who], "{key} worker segments");
}

/// Stop the real reported worker before removing its checkout, preserving its claim
/// while modeling the externally missing worktree of an interrupted acceptance.
pub async fn remove_claimed_worktree(
    t: &TestHub,
    repo: &std::path::Path,
    worker: AgentId,
    tree: &std::path::Path,
) {
    let claim = t.hub.bus.store().claim_of(worker).await.unwrap().unwrap();
    t.stop_agent(worker).await;
    assert_eq!(t.hub.bus.store().claim_of(worker).await.unwrap(), Some(claim));
    super::git::remove_released_worktree(repo, tree).await;
    assert!(!tree.exists());
}
