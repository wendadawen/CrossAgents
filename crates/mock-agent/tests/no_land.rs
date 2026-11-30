//! A round that ends with nothing to merge is recorded as such (`nothing_to_land`), and a hub
//! that starts on rounds recorded before that marks the empty ones — and only those.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{TestHub, git_repo};
use crossagents_api_types::EventKind;
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

async fn agent(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap()
}

async fn idle(t: &TestHub, id: &str) {
    let id = id.parse().unwrap();
    // Idle and staying so: a notice the hub sends as a turn ends can land just after one idle
    // reading, and the delete then met a lead in a new turn and (rightly) kept its checkout.
    tokio::time::timeout(common::wait_limit(), async {
        let mut quiet = 0;
        while quiet < 15 {
            if t.hub.runtime.is_busy(id).await {
                quiet = 0;
            } else {
                quiet += 1;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("agent did not finish its queued turns");
}

/// The run the Work card started, from its beginning to its first detail.
async fn start(t: &TestHub) -> Value {
    let mut w = t.watch().await;
    let proposal = call(
        "work_start",
        json!({ "request": "Add notes.txt.", "title": "Notes" }),
    );
    t.send("lyra", &format!("On a branch. {proposal}")).await;
    w.until(
        "card",
        |e| matches!(&e.kind, EventKind::HumanAsked { item } if item.text == "Notes"),
    )
    .await;
    let all: Value = t.get("/v1/questions").await.json().await.unwrap();
    let item = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["action"] == "work" && i["status"] == "open")
        .unwrap_or_else(|| panic!("no work card in {all}"))
        .clone();
    let resp = t
        .post(
            &format!("/v1/questions/{}/answer", item["id"].as_str().unwrap()),
            json!({ "answer": "开始" }),
        )
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let all: Value = t.get("/v1/questions?all=true").await.json().await.unwrap();
    let id = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == item["id"])
        .and_then(|i| i["run_id"].as_str())
        .unwrap_or_else(|| panic!("the card started no run: {all}"))
        .to_owned();
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    let run = detail["run"].clone();
    let lead = agent(t, run["planner"].as_str().unwrap()).await;
    assert!(
        Path::new(lead["cwd"].as_str().unwrap()).is_dir(),
        "the lead has no checkout: {lead}"
    );
    run
}

/// Polls the run until `done` accepts it; a lead's turn ends asynchronously.
async fn until_run(t: &TestHub, id: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        last = t
            .get(&format!("/v1/runs/{id}"))
            .await
            .json::<Value>()
            .await
            .unwrap();
        if done(&last["run"]) {
            return last["run"].clone();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the run never got there: {last}");
}

/// Waits for the turn `sent` started to end.
///
/// A turn's completion event is published after the inbox marks the agent idle
/// (`runtime.rs`: `inbox.finish_turn()` before `Control::TurnFinished`), so the agent can be
/// idle again — and the next turn already started — while an earlier turn's completion is
/// still on its way. Waiting for "the lead's next turn completion" would then catch that
/// earlier one and read the checkout before the new turn wrote anything; the message id
/// tells the turns apart.
async fn until_answered(w: &mut common::Watcher, sent: &Value, what: &str) {
    let id = sent["message_id"].as_str().unwrap_or_default().to_owned();
    w.until(what, |e| {
        matches!(&e.kind, EventKind::AgentTurnCompleted { message_id, .. } if message_id.to_string() == id)
    })
    .await;
}

/// The lead writes a file and closes the run; the run is `completed` and never landed.
async fn finish_with_a_change(t: &TestHub, run: &Value) -> Value {
    let lead = run["planner"].as_str().unwrap();
    let mut w = t.watch().await;
    let text = format!(
        "Wrap up. [write notes.txt=hello] {}",
        call("run_finish", json!({ "summary": "wrote notes" }))
    );
    let sent = t.send(lead, &text).await;
    let ended = until_run(t, run["id"].as_str().unwrap(), |r| {
        r["status"] == "completed"
    })
    .await;
    until_answered(&mut w, &sent, "closing turn ended").await;
    idle(t, lead).await;
    ended
}

async fn setup() -> (tempfile::TempDir, TestHub) {
    let repo = git_repo();
    let t = TestHub::start().await;
    t.add_agent_in("lyra", Some("opus"), "worker", repo.path())
        .await;
    (repo, t)
}

async fn run_of(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/runs/{id}"))
        .await
        .json::<Value>()
        .await
        .unwrap()["run"]
        .clone()
}

/// Finishing a round that changed nothing marks it; one with a change is not marked.
#[tokio::test]
async fn finishing_without_changes_marks_the_round() {
    let (_repo, t) = setup().await;
    let empty = start(&t).await;
    let id = empty["id"].as_str().unwrap();
    let resp = t.post(&format!("/v1/runs/{id}/finish"), json!({})).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let done = run_of(&t, id).await;
    assert_eq!(done["status"], "completed", "{done}");
    assert!(done["landed"].is_null());
    assert_eq!(done["nothing_to_land"], true, "{done}");

    let changed = start(&t).await;
    let ended = finish_with_a_change(&t, &changed).await;
    assert_eq!(ended["status"], "completed");
    assert_eq!(ended["nothing_to_land"], false, "{ended}");
}

/// A hub that starts on rounds recorded before the mark fixes the empty one, not the other.
#[tokio::test]
async fn startup_marks_old_empty_rounds_only() {
    let (_repo, t) = setup().await;
    let empty = start(&t).await;
    let empty_id = empty["id"].as_str().unwrap().to_owned();
    let resp = t
        .post(&format!("/v1/runs/{empty_id}/finish"), json!({}))
        .await;
    assert_eq!(resp.status(), 200);
    let changed = start(&t).await;
    let changed_id = changed["id"].as_str().unwrap().to_owned();
    finish_with_a_change(&t, &changed).await;

    let home = t.restart_home().await;
    // As recorded by an older build: no such field.
    let db = crossagents_hub::Paths::new(home.path()).db();
    let out = std::process::Command::new("sqlite3")
        .arg(&db)
        .arg("UPDATE runs SET data = json_remove(data, '$.nothing_to_land')")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let t = TestHub::start_in(home, |_| {}).await;
    assert_eq!(run_of(&t, &empty_id).await["nothing_to_land"], true);
    assert_eq!(run_of(&t, &changed_id).await["nothing_to_land"], false);
}
