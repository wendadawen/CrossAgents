//! A stalled task goes back to running when its session works again: on a new turn, or
//! when the lead hands it back to the same session (`task_assign`, `fresh: false`).

mod common;

use std::path::Path;

use common::{TestHub, Watcher, git_repo};
use crossagents_api_types::{Event, EventKind, TaskStatus};
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

async fn setup(repo: &Path) -> TestHub {
    let t = TestHub::start().await;
    t.add_agent_in("boss", Some("opus"), "planner", repo).await;
    t.add_agent_in("rex", Some("haiku"), "worker", repo).await;
    t
}

async fn start(t: &TestHub, goal: &str) -> Value {
    let plan = json!([{ "key": "a", "title": "task a", "spec": { "goal": goal } }]);
    let request = format!(
        "Build it. {}",
        call("plan_submit", json!({ "tasks": plan }))
    );
    let resp = t
        .post(
            "/v1/runs",
            json!({ "request": request, "planner": "boss", "worker": "rex",
                    "policy": { "plan_approval": "auto" } }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json().await.unwrap()
}

fn reached(want: TaskStatus) -> impl Fn(&Event) -> bool {
    move |e| matches!(&e.kind, EventKind::TaskStatusChanged { key, to, .. } if key == "a" && *to == want)
}

async fn task_a(t: &TestHub, run: &Value) -> Value {
    let id = run["id"].as_str().unwrap();
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    detail["tasks"][0].clone()
}

/// The worker session that took task `a`.
async fn worker_of(w: &mut Watcher) -> (crossagents_api_types::AgentId, String) {
    let e = w
        .until(
            "task handed off",
            |e| matches!(&e.kind, EventKind::TaskHandedOff { .. }),
        )
        .await;
    let EventKind::TaskHandedOff { handoff, .. } = e.kind else {
        unreachable!()
    };
    (handoff.to, handoff.to_name)
}

#[tokio::test]
async fn a_stalled_task_runs_again_when_its_session_starts_a_turn() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let run = start(&t, "[write a.txt=alpha]").await;
    let (worker, _) = worker_of(&mut w).await;
    w.until("stalled", reached(TaskStatus::Stalled)).await;

    t.send(&worker.to_string(), "carry on please").await;
    w.until("running again", reached(TaskStatus::Running)).await;
    let task = task_a(&t, &run).await;
    assert_eq!(task["assignee"], worker.to_string(), "{task}");
}

#[tokio::test]
async fn task_assign_to_the_same_session_wakes_a_stalled_task() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let run = start(&t, "[write a.txt=alpha]").await;
    let (worker, name) = worker_of(&mut w).await;
    w.until("stalled", reached(TaskStatus::Stalled)).await;

    let lead = run["planner"].as_str().unwrap();
    t.send(
        lead,
        &call(
            "task_assign",
            json!({ "task": "a", "to": name, "fresh": false }),
        ),
    )
    .await;
    w.until("running again", reached(TaskStatus::Running)).await;
    let input = w
        .find(
            "the wake-up message",
            |e| matches!(&e.kind, EventKind::AgentInput { id, text, .. } if *id == worker && text.contains("carry on with task #a")),
        )
        .await;
    assert!(matches!(input.kind, EventKind::AgentInput { .. }));
    let task = task_a(&t, &run).await;
    assert_eq!(task["assignee"], worker.to_string(), "{task}");
}

#[tokio::test]
async fn task_assign_to_the_same_session_is_refused_while_it_runs() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let run = start(&t, "[write a.txt=alpha]").await;
    let (worker, name) = worker_of(&mut w).await;
    w.until("stalled", reached(TaskStatus::Stalled)).await;
    // A long turn: the task is running again, with its session in the turn.
    t.send(&worker.to_string(), "[slow]").await;
    w.until("running again", reached(TaskStatus::Running)).await;

    let lead = run["planner"].as_str().unwrap();
    t.send(
        lead,
        &call(
            "task_assign",
            json!({ "task": "a", "to": name, "fresh": false }),
        ),
    )
    .await;
    // The lead's call is answered with a refusal: wait for it to be done with it.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let task = task_a(&t, &run).await;
    assert_eq!(task["status"], "running", "{task}");
    assert_eq!(task["assignee"], worker.to_string(), "{task}");
    assert_eq!(task["handoffs"].as_array().unwrap().len(), 1, "{task}");
}
