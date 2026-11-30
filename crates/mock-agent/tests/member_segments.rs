//! A teammate is one person with one conversation (docs/tasks: 队员就是一个人、一个对话): a
//! task is not done by an execution session cloned from the teammate. The teammate itself moves
//! into the task's worktree in a new CLI session — a segment of its own life — works there until
//! the task ends, and goes home with its own conversation, model and account as they were.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{TestHub, Watcher, git_repo, native_plugin};
use crossagents_api_types::{AgentId, EventKind, RunStatus, TaskStatus};
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

fn same_dir(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok()
}

/// `Orchestrator::short`: the id without dashes, last 8 characters.
fn short(id: &str) -> String {
    let id = id.replace('-', "");
    id[id.len() - 8..].to_owned()
}

/// `[call plan_submit {tasks}]` whose strings hide their `[` (as `\u{1}`): the lead's mock acts
/// on markers anywhere in its kickoff, and the plan is in there. The worker gets the task's
/// goal decoded, markers and all.
fn plan(tasks: Value) -> String {
    fn hide(v: &mut Value) {
        match v {
            Value::String(s) => *s = s.replace('[', "\u{1}"),
            Value::Array(a) => a.iter_mut().for_each(hide),
            Value::Object(o) => o.values_mut().for_each(hide),
            _ => {}
        }
    }
    let mut args = json!({ "tasks": tasks });
    hide(&mut args);
    format!(
        "[call plan_submit {}]",
        args.to_string().replace("\\u0001", "\\u005b")
    )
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

/// A worker's goal: `markers`, then report done.
fn goal(markers: &str) -> String {
    format!(
        "{markers} {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "done" })
        )
    )
}

fn task(key: &str, goal: String, assignee: &str, allow: &[&str]) -> Value {
    json!({
        "key": key, "title": format!("task {key}"), "assignee": assignee,
        "spec": { "goal": goal, "scope": { "allow": allow } },
    })
}

async fn run_with(t: &TestHub, planner: &str, worker: &str, request: String, auto: bool) -> Value {
    let resp = t
        .post(
            "/v1/runs",
            json!({ "request": request, "planner": planner, "worker": worker, "auto_approve": auto }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json().await.unwrap()
}

async fn run_ends(w: &mut Watcher, run: &Value) {
    let id = run["id"].as_str().unwrap().to_owned();
    w.until("run completed", |e| {
        matches!(&e.kind, EventKind::RunStatusChanged { id: rid, to: RunStatus::Completed, .. }
            if rid.to_string() == id)
    })
    .await;
}

/// Waits for `agent` to be back in `home`.
async fn back_home(w: &mut Watcher, agent: AgentId, home: &Path) {
    w.find("back home", |e| {
        matches!(&e.kind, EventKind::AgentUpdated { agent: a } if a.id == agent && same_dir(&a.cwd, home))
    })
    .await;
}

/// What `agent` said so far.
fn said(w: &Watcher, agent: AgentId) -> String {
    w.seen
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::AgentOutput { id, text, .. } if *id == agent => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The word after the last `marker` in `text`.
fn after<'a>(text: &'a str, marker: &str) -> &'a str {
    text.rsplit(marker)
        .next()
        .filter(|_| text.contains(marker))
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or_else(|| panic!("no {marker} in {text}"))
}

async fn tasks_of(t: &TestHub, run: &Value) -> Vec<Value> {
    let detail: Value = t
        .get(&format!("/v1/runs/{}", run["id"].as_str().unwrap()))
        .await
        .json()
        .await
        .unwrap();
    detail["tasks"].as_array().unwrap().clone()
}

/// Every agent, execution sessions cloned for tasks included.
async fn agent_count(t: &TestHub) -> usize {
    let all: Value = t
        .get("/v1/agents?executions=true")
        .await
        .json()
        .await
        .unwrap();
    all["agents"].as_array().unwrap().len()
}

async fn turn_of(w: &mut Watcher, agent: AgentId) {
    w.until(
        "turn completed",
        |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == agent),
    )
    .await;
}

async fn idle(t: &TestHub, id: AgentId) {
    tokio::time::timeout(common::wait_limit(), async {
        loop {
            if !t.hub.runtime.is_busy(id).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the agent did not go idle");
}

fn segment_of(key: &'static str, agent: AgentId) -> impl Fn(&crossagents_api_types::Event) -> bool {
    move |e| matches!(&e.kind, EventKind::AgentSegmentStarted { id, key: k, .. } if *id == agent && k == key)
}

// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_task_goes_to_the_teammate_itself_which_comes_home_with_its_own_conversation() {
    let repo = git_repo();
    let t = TestHub::start_with(native_plugin).await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let rex = t.add_native("Rex", "worker", repo.path()).await;
    let mut w = t.watch().await;

    // Rex has a conversation of his own before any task.
    t.send("Rex", "hello [session]").await;
    turn_of(&mut w, rex.id).await;
    let own = after(&said(&w, rex.id), "session=").to_owned();
    let before = agent_count(&t).await;

    let a_task = task(
        "a",
        goal("[session] [cwd] [write a.txt=1]"),
        "Rex",
        &["a.txt"],
    );
    let a = run_with(
        &t,
        "Pia",
        "Rex",
        format!("Run A. {}", plan(json!([a_task]))),
        true,
    )
    .await;
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "a",
        &format!("{} {}", accept("a"), finish()),
    )
    .await;
    run_ends(&mut w, &a).await;
    back_home(&mut w, rex.id, repo.path()).await;

    // Rex himself did it: in a new session of his own, in the task's worktree.
    let text = said(&w, rex.id);
    let segment = after(&text, "session=").to_owned();
    assert_ne!(
        segment, own,
        "a new session, not his own conversation: {text}"
    );
    assert!(text.contains(&format!("session={segment} (new)")), "{text}");
    let cwd = after(&text, "cwd=");
    assert!(
        cwd.contains(&short(a["id"].as_str().unwrap())) && cwd.ends_with('a'),
        "{cwd}"
    );
    // Nobody was cloned for it: the same agents as before.
    assert_eq!(agent_count(&t).await, before);

    // The task knows who had it and in which session.
    let tasks = tasks_of(&t, &a).await;
    assert_eq!(tasks[0]["status"], "merged", "{tasks:?}");
    assert_eq!(tasks[0]["handoffs"][0]["to"], json!(rex.id), "{tasks:?}");
    assert_eq!(tasks[0]["handoffs"][0]["to_name"], "Rex", "{tasks:?}");
    assert_eq!(tasks[0]["handoffs"][0]["fresh"], true, "{tasks:?}");
    assert_eq!(tasks[0]["worker_session"], json!(segment), "{tasks:?}");

    // The segment is in Rex's own event stream, from its start to how it ended.
    w.find("segment started", segment_of("a", rex.id)).await;
    let ended = w
        .find("segment ended", |e| {
            matches!(&e.kind, EventKind::AgentSegmentEnded { id, key, status, .. }
                if *id == rex.id && key == "a" && *status == TaskStatus::Merged)
        })
        .await;
    let EventKind::AgentSegmentEnded {
        title,
        run_id,
        session_id,
        ..
    } = ended.kind
    else {
        unreachable!()
    };
    assert_eq!(title, "task a");
    assert_eq!(run_id.to_string(), a["id"].as_str().unwrap());
    assert_eq!(session_id.as_deref(), Some(segment.as_str()));
    // They are in Rex's own event stream, the one his page reads.
    let own_stream = t
        .hub
        .bus
        .store()
        .agent_events(rex.id, 0, 1000)
        .await
        .unwrap();
    for (name, found) in [
        (
            "agent.segment_started",
            own_stream
                .iter()
                .any(|e| matches!(e.kind, EventKind::AgentSegmentStarted { .. })),
        ),
        (
            "agent.segment_ended",
            own_stream
                .iter()
                .any(|e| matches!(e.kind, EventKind::AgentSegmentEnded { .. })),
        ),
    ] {
        assert!(found, "{name} is in his own stream");
    }

    // Back at home he picks his own conversation up again: the session he had before.
    let seen = w.seen.len();
    t.send("Rex", "welcome back [session]").await;
    turn_of(&mut w, rex.id).await;
    let back = said(&w, rex.id);
    assert_eq!(after(&back, "session="), own, "{back}");
    assert!(back.contains(&format!("session={own} (resumed)")), "{back}");
    assert!(w.seen.len() > seen);
    assert!(t.agent("Rex").await.archived_at.is_none());
}

#[tokio::test]
async fn a_rework_rejoins_the_session_of_its_task() {
    let repo = git_repo();
    let t = TestHub::start_with(native_plugin).await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let rex = t.add_native("Rex", "worker", repo.path()).await;
    let mut w = t.watch().await;

    let a_task = task(
        "a",
        goal("[session] [cwd] [write a.txt=1]"),
        "Rex",
        &["a.txt"],
    );
    let a = run_with(
        &t,
        "Pia",
        "Rex",
        format!("Run A. {}", plan(json!([a_task]))),
        true,
    )
    .await;
    // Rex reports. Something ends his session meanwhile (the hub renews it, say): his next
    // session would start clean.
    w.until("reported", |e| {
        matches!(&e.kind, EventKind::TaskStatusChanged { key, to: TaskStatus::Passed, .. } if key == "a")
    })
    .await;
    idle(&t, rex.id).await;
    let first = said(&w, rex.id);
    let segment = after(&first, "session=").to_owned();
    assert!(
        first.contains(&format!("session={segment} (new)")),
        "{first}"
    );
    assert!(
        t.hub
            .runtime
            .renew(&crossagents_core::AgentKey::Id(rex.id))
            .await
            .unwrap()
    );

    // The lead sends it back: Rex is put back in the task's worktree with the task's own
    // session, and answers there, not in a new conversation.
    let notes = format!(
        "once more [session] [cwd] {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "again" })
        )
    );
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "a",
        &call("task_rework", json!({ "task": "a", "notes": notes })),
    )
    .await;
    w.until(
        "the rework round",
        |e| matches!(&e.kind, EventKind::AgentTurnCompleted { id, .. } if *id == rex.id),
    )
    .await;
    let text = said(&w, rex.id);
    assert_eq!(after(&text, "session="), segment, "{text}");
    assert!(
        text.contains(&format!("session={segment} (resumed)")),
        "the same session, resumed: {text}"
    );
    let cwd = after(&text, "cwd=");
    assert!(
        cwd.contains(&short(a["id"].as_str().unwrap())) && cwd.ends_with('a'),
        "{cwd}"
    );

    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "a",
        &format!("{} {}", accept("a"), finish()),
    )
    .await;
    run_ends(&mut w, &a).await;
    let tasks = tasks_of(&t, &a).await;
    assert_eq!(tasks[0]["worker_session"], json!(segment), "{tasks:?}");
}

#[tokio::test]
async fn a_second_task_for_a_busy_teammate_waits_for_the_first_to_end() {
    let repo = git_repo();
    let t = TestHub::start_with(native_plugin).await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let rex = t.add_native("Rex", "worker", repo.path()).await;
    let mut w = t.watch().await;
    let before = agent_count(&t).await;

    let a_task = task(
        "a",
        goal("[session] [cwd] [sleep 600] [write a.txt=1]"),
        "Rex",
        &["a.txt"],
    );
    let b_task = task(
        "b",
        goal("[session] [cwd] [write b.txt=2]"),
        "Rex",
        &["b.txt"],
    );
    let r = run_with(
        &t,
        "Pia",
        "Rex",
        format!("Run. {}", plan(json!([a_task, b_task]))),
        true,
    )
    .await;

    // While Rex has a, b waits: pending, and no segment began for it.
    w.find("a's segment", segment_of("a", rex.id)).await;
    let tasks = tasks_of(&t, &r).await;
    let status = |key: &str| {
        tasks
            .iter()
            .find(|task| task["key"] == key)
            .map(|task| task["status"].clone())
    };
    assert_eq!(status("b"), Some(json!("pending")), "{tasks:?}");
    assert!(!w.seen.iter().any(segment_of("b", rex.id)));

    // a is accepted: Rex goes home, and b starts with him, in a session of its own.
    common::lead_accepts_when_waiting(&t, &mut w, "Pia", "a", &accept("a")).await;
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "b",
        &format!("{} {}", accept("b"), finish()),
    )
    .await;
    run_ends(&mut w, &r).await;
    let a_ended = w
        .seen
        .iter()
        .position(|e| matches!(&e.kind, EventKind::AgentSegmentEnded { id, key, .. } if *id == rex.id && key == "a"))
        .expect("a's segment ended");
    let b_began = w
        .seen
        .iter()
        .position(segment_of("b", rex.id))
        .expect("b's segment began");
    assert!(a_ended < b_began, "one task at a time");

    let text = said(&w, rex.id);
    let sessions: Vec<&str> = text
        .split("session=")
        .skip(1)
        .filter_map(|s| s.split_whitespace().next())
        .collect();
    assert_eq!(sessions.len(), 2, "{text}");
    assert_ne!(
        sessions[0], sessions[1],
        "each task has its own session: {text}"
    );
    let cwds: Vec<&str> = text
        .split("cwd=")
        .skip(1)
        .filter_map(|s| s.split_whitespace().next())
        .collect();
    assert!(cwds[0].ends_with('a') && cwds[1].ends_with('b'), "{cwds:?}");
    assert_eq!(agent_count(&t).await, before, "nobody was cloned");
}

#[tokio::test]
async fn a_review_is_done_by_the_reviewer_itself_in_a_session_of_its_own() {
    let repo = git_repo();
    let t = TestHub::start_with(|config| {
        native_plugin(config);
        config.plugins.get_mut("native").unwrap().models =
            vec!["mock-native".into(), "mock-critic".into()];
    })
    .await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let _rex = t.add_native("Rex", "worker", repo.path()).await;
    let resp = t
        .post(
            "/v1/agents",
            json!({
                "name": "Ada", "plugin": "native", "model": "mock-critic", "role": "reviewer",
                "cwd": repo.path().display().to_string(),
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let ada: crossagents_api_types::Agent = resp.json().await.unwrap();
    let mut w = t.watch().await;
    let before = agent_count(&t).await;

    // Rex (model mock-native) writes and reports; Ada (model mock-critic) reviews and approves.
    let goal = format!(
        "[session] [cwd] [write#mock-native g.txt=v1] [call@#mock-native task_complete {}] [call@#mock-critic review_submit {}]",
        json!({ "task_id": "{task_id}", "summary": "wrote g" }),
        json!({ "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}", "approve": true, "notes": "lgtm" }),
    );
    let g_task = task("g", goal, "Rex", &["g.txt"]);
    let resp = t
        .post(
            "/v1/runs",
            json!({
                "request": format!("Review it. {}", plan(json!([g_task]))),
                "planner": "Pia", "worker": "Rex", "reviewer": "Ada", "auto_approve": true,
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let run: Value = resp.json().await.unwrap();

    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "g",
        &format!("{} {}", accept("g"), finish()),
    )
    .await;
    run_ends(&mut w, &run).await;
    back_home(&mut w, ada.id, repo.path()).await;

    // Ada herself reviewed: in the task's worktree, in a new session of hers. Nobody was cloned.
    let text = said(&w, ada.id);
    assert!(text.contains("(new)"), "{text}");
    let cwd = after(&text, "cwd=");
    assert!(
        cwd.contains(&short(run["id"].as_str().unwrap())) && cwd.ends_with('g'),
        "{cwd}"
    );
    assert_eq!(agent_count(&t).await, before, "no reviewer was cloned");
    let tasks = tasks_of(&t, &run).await;
    assert_eq!(tasks[0]["status"], "merged", "{tasks:?}");
    let session = after(&text, "session=");
    assert_eq!(tasks[0]["reviewer_session"], json!(session), "{tasks:?}");
    assert_ne!(
        tasks[0]["reviewer_session"], tasks[0]["worker_session"],
        "{tasks:?}"
    );
    // Her segment is in her own stream, as a reviewer's.
    w.find("her segment", |e| {
        matches!(&e.kind, EventKind::AgentSegmentStarted { id, key, role, .. }
            if *id == ada.id && key == "g" && format!("{role:?}") == "Reviewer")
    })
    .await;
    w.find("her segment ended", |e| {
        matches!(&e.kind, EventKind::AgentSegmentEnded { id, key, .. } if *id == ada.id && key == "g")
    })
    .await;
}

#[tokio::test]
async fn a_model_picked_at_approval_is_the_segments_only() {
    let repo = git_repo();
    let t = TestHub::start_with(|config| {
        native_plugin(config);
        config.plugins.get_mut("native").unwrap().models =
            vec!["mock-native".into(), "mock-big".into()];
    })
    .await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let rex = t.add_native("Rex", "worker", repo.path()).await;
    let _zed = t.add_native("Zed", "worker", repo.path()).await;
    let mut w = t.watch().await;
    let before = agent_count(&t).await;

    let a_task = task(
        "a",
        goal("[session] [sleep 600] [write a.txt=1]"),
        "Rex",
        &["a.txt"],
    );
    let a = run_with(
        &t,
        "Pia",
        "Rex",
        format!("Run A. {}", plan(json!([a_task]))),
        false,
    )
    .await;
    w.find("awaiting approval", |e| {
        matches!(
            &e.kind,
            EventKind::RunStatusChanged {
                to: RunStatus::AwaitingApproval,
                ..
            }
        )
    })
    .await;
    let approve = format!("/v1/runs/{}/approve", a["id"].as_str().unwrap());

    // Somebody outside the work group's team cannot be picked, and nothing is created for it.
    let resp = t
        .post(&approve, json!({ "assignees": { "a": "Zed" } }))
        .await;
    assert_eq!(resp.status(), 409, "{}", resp.text().await.unwrap());
    assert_eq!(agent_count(&t).await, before);

    let resp = t
        .post(
            &approve,
            json!({ "overrides": { "a": { "model": "mock-big", "effort": "high" } } }),
        )
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    w.find("Rex's segment", segment_of("a", rex.id)).await;
    // The pick is on the task; nobody was created for it.
    let tasks = tasks_of(&t, &a).await;
    assert_eq!(tasks[0]["model"], "mock-big", "{tasks:?}");
    assert_eq!(tasks[0]["effort"], "high", "{tasks:?}");
    assert_eq!(agent_count(&t).await, before);

    // Rex answers on it during the segment...
    w.until("Rex answers on the pick", |e| {
        matches!(&e.kind, EventKind::AgentOutput { id, text, .. }
            if *id == rex.id && text.contains("model=mock-big"))
    })
    .await;
    let during = t.agent("Rex").await;
    assert_eq!(during.model.as_deref(), Some("mock-big"));
    assert_eq!(during.config["effort"], "high");

    // ...and when the task ends he is back on his own model and effort.
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        "Pia",
        "a",
        &format!("{} {}", accept("a"), finish()),
    )
    .await;
    run_ends(&mut w, &a).await;
    back_home(&mut w, rex.id, repo.path()).await;
    let after = t.agent("Rex").await;
    assert_eq!(after.model.as_deref(), Some("mock-native"), "{after:?}");
    assert!(after.config.get("effort").is_none(), "{:?}", after.config);
    t.send("Rex", "and now?").await;
    w.until("Rex on his own model", |e| {
        matches!(&e.kind, EventKind::AgentOutput { id, text, .. }
            if *id == rex.id && text.contains("model=mock-native") && text.contains("and now?"))
    })
    .await;
}

#[tokio::test]
async fn the_agent_list_leaves_out_execution_sessions_unless_asked() {
    let repo = git_repo();
    let t = TestHub::start_with(native_plugin).await;
    let _pia = t.add_native("Pia", "planner", repo.path()).await;
    let rex = t.add_native("Rex", "worker", repo.path()).await;
    // An execution session from before: it names the teammate it was cloned from.
    let resp = t
        .post(
            "/v1/agents",
            json!({
                "name": "w-abc123-old", "plugin": "native", "model": "mock-native", "role": "worker",
                "cwd": repo.path().display().to_string(),
                "config": { "cloned_from": rex.id.to_string(), "cloned_for": "old" },
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());

    let names = |list: &Value| -> Vec<String> {
        list["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let plain: Value = t.get("/v1/agents").await.json().await.unwrap();
    assert!(
        !names(&plain).contains(&"w-abc123-old".to_owned()),
        "{:?}",
        names(&plain)
    );
    assert!(names(&plain).contains(&"Rex".to_owned()));
    let all: Value = t
        .get("/v1/agents?executions=true")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        names(&all).contains(&"w-abc123-old".to_owned()),
        "{:?}",
        names(&all)
    );
    assert_eq!(names(&all).len(), names(&plain).len() + 1);
}
