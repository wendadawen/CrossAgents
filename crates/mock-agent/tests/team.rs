//! H1-5: the lead recruits and manages teammates; workers split their
//! tasks when the run lets them. Mock agents act on directives in what they receive.

mod common;

use std::path::Path;

use common::{TestHub, git_repo};
use crossagents_api_types::{EventKind, RunStatus, TaskStatus};
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

fn accept(key: &str) -> String {
    call(
        "task_accept",
        json!({ "task": key, "force": true, "reason": "no checks configured" }),
    )
}

fn finish() -> String {
    call("run_finish", json!({ "summary": "done" }))
}

/// A worker goal that writes, then reports with `summary` for its issuer to act on.
fn goal(key: &str, write: &str, summary: &str) -> String {
    format!(
        "{write} {}",
        call("task_complete", json!({ "task": key, "summary": summary }))
    )
}

fn task(key: &str, goal: String) -> Value {
    json!({ "key": key, "title": format!("task {key}"), "spec": { "goal": goal } })
}

async fn setup(repo: &Path) -> TestHub {
    let t = TestHub::start().await;
    t.add_agent_in("boss", Some("opus"), "planner", repo).await;
    t.add_agent_in("coder", Some("haiku"), "worker", repo).await;
    // A second teammate: a part split off a task goes to someone other than its worker.
    t.add_agent_in("aide", Some("haiku"), "worker", repo).await;
    t
}

async fn start_run(t: &TestHub, tasks: Value, policy: Value) -> String {
    let request = format!(
        "Build it. {}",
        call("plan_submit", json!({ "tasks": tasks }))
    );
    let resp = t
        .post(
            "/v1/runs",
            json!({ "request": request, "planner": "boss", "worker": "coder", "team": ["aide"], "policy": policy }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn completed(id: &str) -> impl Fn(&crossagents_api_types::Event) -> bool {
    let id = id.to_owned();
    move |e| {
        matches!(&e.kind, EventKind::RunStatusChanged { id: rid, to: RunStatus::Completed, .. }
            if rid.to_string() == id)
    }
}

fn git_show(repo: &Path, spec: &str) -> String {
    let out = std::process::Command::new("git")
        .args(["show", spec])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn the_lead_recruits_within_the_cap_and_assigns_by_name() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;

    // When a is reported: recruit an opus helper, give it a new task, try a second recruit
    // (over the cap of 1), accept a.
    let b = json!({
        "key": "b", "title": "task b", "assignee": "helper",
        "spec": { "goal": goal("b", "[write b.txt=bee]", &format!("{} {}", accept("b"), finish())) },
        "depends_on": ["a"],
    });
    let lead_steps = format!(
        "{} {} {} {}",
        call(
            "agent_spawn",
            json!({ "name": "helper", "model": "mock-opus", "title": "Helper" })
        ),
        call("task_create", json!({ "tasks": [b] })),
        call("agent_spawn", json!({ "name": "helper2" })),
        accept("a")
    );
    let a = task("a", goal("a", "[write a.txt=ay]", "a done"));
    let id = start_run(
        &t,
        json!([a]),
        json!({ "plan_approval": "auto", "max_agents": 1 }),
    )
    .await;
    // The lead is not handed the report: its steps go to it once a waits, and b's once b waits.
    common::lead_accepts_when_waiting(&t, &mut w, "boss", "a", &lead_steps).await;
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "boss",
        "b",
        &format!("{} {}", accept("b"), finish()),
    )
    .await;
    w.until("run completed", completed(&id)).await;

    assert!(w.output().contains("at most 1"), "{}", w.output());
    let helper: Value = t.get("/v1/agents/helper").await.json().await.unwrap();
    assert_eq!(helper["config"]["spawned_by_run"], json!(id));
    assert_eq!(helper["model"], "mock-opus");
    // b was done by the recruit itself, not by a copy of it: no agent was made for the task.
    let made: Vec<String> = w
        .seen
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::AgentCreated { agent } => Some(agent.name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(made, ["helper"], "only the recruit was created");
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    let b = detail["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["key"] == "b")
        .unwrap();
    assert_eq!(b["handoffs"][0]["to_name"], "helper", "{b}");
    let branch = detail["run"]["branch"].as_str().unwrap();
    assert_eq!(git_show(repo.path(), &format!("{branch}:b.txt")), "bee");
}

#[tokio::test]
async fn workers_cannot_create_tasks() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let p = task(
        "p",
        call("task_create", json!({ "tasks": [task("q", "x".into())] })),
    );
    start_run(&t, json!([p]), json!({ "plan_approval": "auto" })).await;
    w.until("p stalled", |e| {
        matches!(&e.kind, EventKind::TaskStatusChanged { key, to: TaskStatus::Stalled, .. } if key == "p")
    })
    .await;
    assert!(
        w.output().contains("only the run's lead creates tasks"),
        "{}",
        w.output()
    );
}

#[tokio::test]
async fn the_lead_moves_a_teammate_to_a_stronger_model() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let lead = format!(
        "{} {} {}",
        call(
            "agent_set_model",
            json!({ "name": "coder", "model": "mock-opus" })
        ),
        accept("a"),
        finish()
    );
    let a = task("a", goal("a", "[write a.txt=ay]", "a done"));
    let id = start_run(&t, json!([a]), json!({ "plan_approval": "auto" })).await;
    common::lead_accepts_when_waiting(&t, &mut w, "boss", "a", &lead).await;
    w.until("run completed", completed(&id)).await;
    let coder: Value = t.get("/v1/agents/coder").await.json().await.unwrap();
    assert_eq!(coder["model"], "mock-opus");
}

/// A worker whose turn fails before it reports (a model its account cannot run) leaves the
/// task stalled, and the lead is told what the turn failed with, not only that it ended.
#[tokio::test]
async fn a_failed_turn_tells_the_lead_why_the_task_stalled() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let a = task("a", "[fail#mock-haiku]".into());
    start_run(&t, json!([a]), json!({ "plan_approval": "auto" })).await;
    w.until("the lead told why", |e| {
        matches!(&e.kind, EventKind::AgentOutput { text, .. }
            if text.contains("turn failed before it could report") && text.contains("mock-gone"))
    })
    .await;
    assert!(w.output().contains("task_assign"), "{}", w.output());
}

/// A model no logged-in account runs is refused when the lead recruits on it or moves a
/// teammate to it, rather than giving an agent that fails on every turn (Kiran: a Claude
/// agent on a CodeBuddy model).
#[tokio::test]
async fn the_lead_cannot_put_a_teammate_on_a_model_nobody_runs() {
    let repo = git_repo();
    let t = setup(repo.path()).await;
    let mut w = t.watch().await;
    let lead = format!(
        "{} {} {} {}",
        call(
            "agent_spawn",
            json!({ "name": "wrong", "model": "no-such-model-zz" })
        ),
        call(
            "agent_set_model",
            json!({ "name": "coder", "model": "no-such-model-zz" })
        ),
        accept("a"),
        finish()
    );
    let a = task("a", goal("a", "[write a.txt=ay]", "a done"));
    let id = start_run(&t, json!([a]), json!({ "plan_approval": "auto" })).await;
    common::lead_accepts_when_waiting(&t, &mut w, "boss", "a", &lead).await;
    w.until("run completed", completed(&id)).await;
    // The lead's turn prints what its calls answered once it ends, after run_finish.
    w.until("the lead's calls answered", |e| {
        matches!(&e.kind, EventKind::AgentOutput { text, .. } if text.contains("cannot run model"))
    })
    .await;

    let out = w.output();
    assert!(
        out.contains("no logged-in account runs model no-such-model-zz"),
        "{out}"
    );
    assert!(out.contains("cannot run model no-such-model-zz"), "{out}");
    assert_eq!(t.get("/v1/agents/wrong").await.status(), 404);
    let coder: Value = t.get("/v1/agents/coder").await.json().await.unwrap();
    assert_eq!(coder["model"], "haiku");
}

/// A conversation outside any run recruits for itself, within its policy; every refusal says
/// why, and archiving the conversation archives its recruit.
#[tokio::test]
async fn a_conversation_recruits_within_its_policy() {
    let t = TestHub::start().await;
    let resp = t
        .post(
            "/v1/agents",
            json!({
                "name": "Chatty", "plugin": "mock", "role": "worker",
                "cwd": t.home.path().display().to_string(),
                "config": { "policy": { "max_agents": 1 } },
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let chatty: Value = resp.json().await.unwrap();
    let mut w = t.watch().await;

    let text = [
        call(
            "agent_spawn",
            json!({ "name": "Haiku", "model": "mock-opus" }),
        ),
        call("agent_spawn", json!({ "model": "no-such-model-zz" })),
        call("agent_spawn", json!({ "model": "mock-opus" })),
        call(
            "agent_spawn",
            json!({ "model": "mock-opus", "name": "Second" }),
        ),
    ]
    .join(" ");
    t.send("Chatty", &text).await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let out = w.output();
    assert!(out.contains("vendor or model word"), "{out}");
    assert!(
        out.contains("no logged-in account runs model no-such-model-zz"),
        "{out}"
    );
    assert!(out.contains("at most 1 teammates"), "{out}");

    let agents: Value = t.get("/v1/agents").await.json().await.unwrap();
    // The conversation's team is the team of the work group its first recruit gave it.
    let transcript: Value = t
        .get("/v1/agents/Chatty/transcript")
        .await
        .json()
        .await
        .unwrap();
    assert!(transcript["work_id"].is_string(), "{transcript}");
    let recruits: Vec<&Value> = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| transcript["team"].as_array().unwrap().contains(&a["id"]))
        .collect();
    assert_eq!(recruits.len(), 1, "{agents}");
    let recruit = recruits[0];
    // That group is led by the conversation, has no round yet, and holds the recruit.
    let work: Value = t
        .get(&format!(
            "/v1/works/{}",
            transcript["work_id"].as_str().unwrap()
        ))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(work["work"]["lead"], chatty["id"], "{work}");
    assert_eq!(work["work"]["team"], json!([recruit["id"]]), "{work}");
    assert_eq!(recruit["model"], "mock-opus");
    assert_eq!(recruit["name_source"], "generated");
    assert!(
        !crossagents_core::names::is_vendor_word(recruit["name"].as_str().unwrap(), &[]),
        "{recruit}"
    );

    // Archiving the conversation archives its recruit; restoring brings both back.
    let resp = t
        .post("/v1/agents/Chatty/archive", json!({ "archived": true }))
        .await;
    assert_eq!(resp.status(), 200);
    let id = recruit["id"].as_str().unwrap();
    let archived: Value = t
        .get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(archived["archived_at"].is_string(), "{archived}");
    let resp = t
        .post("/v1/agents/Chatty/messages", json!({ "text": "hi" }))
        .await;
    assert_eq!(
        resp.status(),
        409,
        "an archived conversation takes no messages"
    );
    t.post("/v1/agents/Chatty/archive", json!({ "archived": false }))
        .await;
    let restored: Value = t
        .get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(restored["archived_at"].is_null(), "{restored}");
}

/// A conversation that already leads a work group recruits into that group's team: one
/// team per conversation, not a second one beside it.
#[tokio::test]
async fn a_work_groups_lead_recruits_into_the_groups_team() {
    let t = TestHub::start().await;
    let resp = t
        .post(
            "/v1/agents",
            json!({
                "name": "Boss", "plugin": "mock", "role": "worker",
                "cwd": t.home.path().display().to_string(),
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let work: Value = t
        .post("/v1/works", json!({ "title": "group", "lead": "Boss" }))
        .await
        .json()
        .await
        .unwrap();
    let work_id = work["id"].as_str().unwrap().to_owned();
    let mut w = t.watch().await;
    t.send(
        "Boss",
        &call(
            "agent_spawn",
            json!({ "model": "mock-opus", "name": "Ann" }),
        ),
    )
    .await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;

    let ann: Value = t.get("/v1/agents/Ann").await.json().await.unwrap();
    let transcript: Value = t
        .get("/v1/agents/Boss/transcript")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(transcript["work_id"], json!(work_id), "{transcript}");
    assert_eq!(transcript["team"], json!([ann["id"]]), "{transcript}");
    let works: Value = t.get("/v1/works").await.json().await.unwrap();
    assert_eq!(works["works"].as_array().unwrap().len(), 1, "{works}");
}

#[tokio::test]
async fn archiving_a_conversation_takes_only_the_teammates_it_recruited() {
    let t = TestHub::start().await;
    for name in ["Boss", "Pal"] {
        let resp = t
            .post(
                "/v1/agents",
                json!({
                    "name": name, "plugin": "mock", "role": "worker",
                    "cwd": t.home.path().display().to_string(),
                }),
            )
            .await;
        assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    }
    let work: Value = t
        .post("/v1/works", json!({ "title": "group", "lead": "Boss" }))
        .await
        .json()
        .await
        .unwrap();
    let work_id = work["id"].as_str().unwrap().to_owned();
    let mut w = t.watch().await;
    t.send(
        "Boss",
        &call(
            "agent_spawn",
            json!({ "model": "mock-opus", "name": "Ann" }),
        ),
    )
    .await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    // An existing conversation picked into the team.
    let resp = t
        .client
        .put(format!("{}/v1/works/{work_id}/team", t.base))
        .bearer_auth(&t.hub.token)
        .json(&json!({ "members": ["Ann", "Pal"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());

    let archived = |key: &'static str| {
        let t = &t;
        async move {
            !t.get(&format!("/v1/agents/{key}"))
                .await
                .json::<Value>()
                .await
                .unwrap()["archived_at"]
                .is_null()
        }
    };
    for (flag, expect) in [(true, true), (false, false)] {
        let resp = t
            .post("/v1/agents/Boss/archive", json!({ "archived": flag }))
            .await;
        assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
        assert_eq!(archived("Boss").await, expect);
        assert_eq!(archived("Ann").await, expect, "recruit follows");
        assert!(!archived("Pal").await, "picked-in conversation stays");
    }
}
