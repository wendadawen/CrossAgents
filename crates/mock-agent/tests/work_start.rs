//! A conversation proposes a Work and the person starts or declines it,
//! and a lead whose run ended starts another one in the same repository.

mod common;

use common::{TestHub, git_repo};
use crossagents_api_types::{AgentStatus, EventKind};
use serde_json::{Value, json};

fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

/// The open Work card `lyra` put up.
async fn card(t: &TestHub) -> Value {
    let all: Value = t.get("/v1/questions").await.json().await.unwrap();
    all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["action"] == "work" && i["status"] == "open")
        .cloned()
        .unwrap_or_else(|| panic!("no work card in {all}"))
}

async fn propose(t: &TestHub, lyra: crossagents_core::AgentId) -> Value {
    let mut w = t.watch().await;
    let proposal = call(
        "work_start",
        json!({ "request": "Add notes.txt with the agreed wording.", "title": "Add notes" }),
    );
    t.send(lyra, &format!("Let's do it on a branch. {proposal}"))
        .await;
    w.until(
        "card",
        |e| matches!(&e.kind, EventKind::HumanAsked { item } if item.text == "Add notes"),
    )
    .await;
    // Most tests start from an idle proposer; the separate waiting test exercises the
    // case where a person answers the card while its proposer is still busy.
    w.until("the proposer's turn ended", |e| {
        matches!(
            e.kind,
            EventKind::AgentStatusChanged {
                to: AgentStatus::Idle,
                ..
            }
        )
    })
    .await;
    card(t).await
}

/// Answers a Work card with 开始, and returns the run it started.
async fn start(t: &TestHub, item: &Value) -> Value {
    let resp = t
        .post(
            &format!("/v1/questions/{}/answer", item["id"].as_str().unwrap()),
            json!({ "answer": "开始" }),
        )
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let all: Value = t.get("/v1/questions?all=true").await.json().await.unwrap();
    let answered = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == item["id"])
        .unwrap_or_else(|| panic!("the card is gone from {all}"))
        .clone();
    let id = answered["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the card started no run: {answered}"));
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    detail["run"].clone()
}

async fn agent(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn starting_a_proposed_work_runs_it_on_its_own_branch() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let lyra = t
        .add_agent_in("lyra", Some("opus"), "worker", repo.path())
        .await;

    let item = propose(&t, lyra.id).await;
    assert_eq!(item["detail"], "Add notes.txt with the agreed wording.");
    assert!(item["run_id"].is_null());

    let run = start(&t, &item).await;
    assert_eq!(run["title"], "Add notes");
    assert_eq!(run["request"], "Add notes.txt with the agreed wording.");
    // lyra's driver (ACP) cannot resume its session elsewhere: a copy leads it in the run's
    // checkout, the run says so, and the conversation stays where it was.
    assert_ne!(run["planner"], json!(lyra.id));
    assert_eq!(
        run["lead_note"], "主导是复制出来的，没带上原会话的上下文",
        "{run}"
    );
    let lead = agent(&t, run["planner"].as_str().unwrap()).await;
    assert!(
        lead["cwd"].as_str().unwrap().contains("integration"),
        "{lead}"
    );
    let me = agent(&t, &lyra.id.to_string()).await;
    assert_eq!(me["cwd"], json!(lyra.cwd));

    let all: Value = t.get("/v1/questions?all=true").await.json().await.unwrap();
    let done = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == item["id"])
        .unwrap();
    assert_eq!(done["run_id"], run["id"]);
}
#[tokio::test]
async fn declining_starts_nothing() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let lyra = t
        .add_agent_in("lyra", Some("opus"), "worker", repo.path())
        .await;

    let item = propose(&t, lyra.id).await;
    let resp = t
        .post(
            &format!("/v1/questions/{}/answer", item["id"].as_str().unwrap()),
            json!({ "answer": "不用" }),
        )
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let runs: Value = t.get("/v1/runs").await.json().await.unwrap();
    assert_eq!(runs["runs"].as_array().unwrap().len(), 0, "{runs}");
}
/// The source is on the run from its first record, so the first
/// `RunCreated` already names it; nothing writes it in afterwards.
#[tokio::test]
async fn the_first_run_created_event_names_the_source_chat() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let lyra = t
        .add_agent_in("lyra", Some("opus"), "worker", repo.path())
        .await;

    let item = propose(&t, lyra.id).await;
    let mut w = t.watch().await;
    let run = start(&t, &item).await;
    let created = w
        .find("run created", |e| {
            matches!(&e.kind, EventKind::RunCreated { run: r } if r.id.to_string() == run["id"])
        })
        .await;
    let EventKind::RunCreated { run: created } = created.kind else {
        unreachable!()
    };
    assert_eq!(created.origin_chat_id, Some(lyra.id));
    assert_ne!(created.planner, lyra.id);
}
/// Deleting a child run leaves its source conversation as it was.
#[tokio::test]
async fn deleting_a_child_run_keeps_its_source_chat() {
    let repo = git_repo();
    let t = TestHub::start().await;
    let lyra = t
        .add_agent_in("lyra", Some("opus"), "worker", repo.path())
        .await;
    let run = start(&t, &propose(&t, lyra.id).await).await;
    let id = run["id"].as_str().unwrap();

    let resp = t.post(&format!("/v1/runs/{id}/cancel"), json!({})).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let resp = t.delete(&format!("/v1/runs/{id}")).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());

    let chat = agent(&t, &lyra.id.to_string()).await;
    assert!(chat["archived_at"].is_null(), "{chat}");
    assert_eq!(chat["cwd"], json!(lyra.cwd), "{chat}");
    // Its conversation is still there and still answers.
    let mut w = t.watch().await;
    t.send(lyra.id, "Still here?").await;
    w.until(
        "the source chat answered",
        |e| matches!(&e.kind, EventKind::AgentTurnCompleted { id, .. } if *id == lyra.id),
    )
    .await;
}
