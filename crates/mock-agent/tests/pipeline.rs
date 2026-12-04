//! Runs driven by their agents, with mock agents driven by
//! directives: plan → approve → dispatch → the issuer checks → accept / rework / drop.
//!
//! Mock agents act only on directives in what they receive, so each test writes the next
//! agent's step into the message that agent will get: a worker's summary carries the
//! planner's `task_accept`, a question carries the `task_answer`.

mod common;

use std::path::Path;

use common::{TestHub, call, git_repo, run_status_is, setup_team, task_is, types};
use crossagents_api_types::{EventKind, RunStatus, TaskStatus};
use serde_json::{Value, json};

/// The planner's step after a task is reported: accept it. Most tasks here have no checks, so
/// the accept is a forced one: it says why it takes the work unverified.
fn accept(key: &str) -> String {
    call(
        "task_accept",
        json!({ "task": key, "force": true, "reason": "no checks configured" }),
    )
}

/// After the last task: accept it, then close the run.
fn accept_last(key: &str) -> String {
    format!(
        "{} {}",
        accept(key),
        call("run_finish", json!({ "summary": "all done" }))
    )
}

/// A worker goal: run `directives`, then report done with `summary` (which the issuer reads).
fn goal(directives: &str, summary: &str) -> String {
    format!(
        "{directives} {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": summary })
        )
    )
}

/// The planner's request: submit `tasks` as the plan.
fn request(tasks: Value) -> String {
    format!(
        "Build it. {}",
        call("plan_submit", json!({ "tasks": tasks }))
    )
}

fn task(key: &str, goal: String, deps: &[&str]) -> Value {
    json!({
        "key": key,
        "title": format!("task {key}"),
        "spec": { "goal": goal },
        "depends_on": deps,
    })
}

/// Passes when `file` is tracked and contains `word` (works in cmd and sh alike).
fn has(file: &str, word: &str) -> String {
    format!("git grep -q {word} -- {file}")
}

async fn start_run(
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
    let resp = t.post("/v1/works", body).await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let run: Value = resp.json().await.unwrap();
    run["id"].as_str().unwrap().to_owned()
}

fn git_show(repo: &Path, spec: &str) -> String {
    let out = std::process::Command::new("git")
        .args(["show", spec])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn detail(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap()
}

#[tokio::test]
async fn the_planner_accepts_what_workers_report() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;

    let mut a = task("a", goal("[write a.txt=alpha]", "wrote a"), &[]);
    a["spec"]["acceptance"] = json!([has("a.txt", "alpha")]);
    let b = task("b", goal("[write b.txt=beta]", "wrote b"), &["a"]);
    let id = start_run(&t, boss, coder, request(json!([a, b])), json!({})).await;
    w.until(
        "awaiting approval",
        run_status_is(&id, RunStatus::AwaitingApproval),
    )
    .await;
    // Who each one is shows by what it does now, not by a role: boss leads the run.
    let agents: Value = t.get("/v1/agents").await.json().await.unwrap();
    let by_name = |agents: &Value, name: &str| -> Value {
        agents["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name} in {agents}"))
    };
    let boss_json = by_name(&agents, "boss");
    assert_eq!(boss_json["now"]["kind"], "lead", "{boss_json}");
    assert_eq!(boss_json["now"]["run_id"], id.as_str());
    assert!(boss_json["now"]["run_title"].is_string(), "{boss_json}");
    assert!(boss_json["now"]["task_key"].is_null(), "{boss_json}");
    assert!(by_name(&agents, "coder")["now"].is_null());
    let resp = t.post(&format!("/v1/runs/{id}/approve"), json!({})).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    // The lead is not handed the reports: it accepts each once it waits for it.
    common::lead_accepts_when_waiting(&t, &mut w, boss, "a", &accept("a")).await;
    common::lead_accepts_when_waiting(&t, &mut w, boss, "b", &accept_last("b")).await;
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;

    // a's optional check ran when its worker reported; b had none.
    let checks: Vec<(String, bool)> = w
        .seen
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::TaskChecked {
                key,
                expected_commands,
                checks,
                ..
            } => Some((
                key.clone(),
                crossagents_core::CheckResult::matches_commands(checks, expected_commands),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(checks, [("a".into(), true)], "{:?}", types(&w.seen));

    let detail = detail(&t, &id).await;
    let branch = detail["run"]["branch"].as_str().unwrap();
    for task in detail["tasks"].as_array().unwrap() {
        assert_eq!(task["status"], "merged", "{task}");
        assert_eq!(task["issuer"], detail["run"]["planner"]);
    }
    assert_eq!(git_show(repo.path(), &format!("{branch}:a.txt")), "alpha");
    assert_eq!(git_show(repo.path(), &format!("{branch}:b.txt")), "beta");
    assert!(
        !repo.path().join("a.txt").exists(),
        "the person's checkout is untouched"
    );

    // The planner is not handed the worker's report: it was told that a waited for it, with
    // its checks' result (the notice is what it reads).
    let said = w
        .seen
        .iter()
        .find_map(|e| match &e.kind {
            EventKind::NoticeRecorded { line, .. }
                if line.contains("#a waits for your acceptance") =>
            {
                Some(line.clone())
            }
            _ => None,
        })
        .expect("a's acceptance notice");
    assert!(said.contains("checks passed"), "{said}");

    // Each task was done by the teammate itself, in a segment of its own: nobody was made
    // for a task, nobody is archived, and nobody is still busy.
    let agents: Value = t
        .get("/v1/agents")
        .await
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["boss", "coder"], "{agents}");
    for a in agents["agents"].as_array().unwrap() {
        assert!(a["archived_at"].is_null(), "{a}");
        assert!(a["now"].is_null(), "{a}");
    }
    for task in detail["tasks"].as_array().unwrap() {
        assert_eq!(task["handoffs"][0]["to_name"], "coder", "{task}");
        assert!(task["worker_session"].is_string(), "{task}");
    }
}

#[tokio::test]
async fn rework_sends_the_task_back_with_notes() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;

    let rework = call(
        "task_rework",
        json!({ "task": "b", "notes": "it should say beta" }),
    );
    let worker = format!(
        "[write@1 b.txt=wrong] [write@2 b.txt=beta] {} {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "v1" })
        )
        .replacen("[call ", "[call@1 ", 1),
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "v2" })
        )
        .replacen("[call ", "[call@2 ", 1),
    );
    let id = start_run(
        &t,
        boss,
        coder,
        request(json!([task("b", worker, &[])])),
        json!({ "policy": { "plan_approval": "auto" } }),
    )
    .await;
    // The lead is not handed the reports: it sends the rework once the first waits, then accepts.
    common::lead_accepts_when_waiting(&t, &mut w, boss, "b", &rework).await;
    common::lead_accepts_when_waiting(&t, &mut w, boss, "b", &accept_last("b")).await;
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;
    let detail = detail(&t, &id).await;
    let task = &detail["tasks"][0];
    assert_eq!(task["attempts"], 2, "{task}");
    let branch = detail["run"]["branch"].as_str().unwrap();
    assert_eq!(git_show(repo.path(), &format!("{branch}:b.txt")), "beta");
}
#[tokio::test]
async fn questions_go_to_the_issuer_and_answers_come_back() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;

    // The planner's answer carries the worker's next steps; the question carries the answer.
    let complete = call(
        "task_complete",
        json!({ "task_id": "{task_id}", "summary": "blue" }),
    );
    let answer = call(
        "task_answer",
        json!({ "task": "h", "answer": format!("[write color.txt=blue] {complete}") }),
    );
    let ask = call(
        "task_ask",
        json!({ "task_id": "{task_id}", "question": format!("which color? {answer}") }),
    );
    let id = start_run(
        &t,
        boss,
        coder,
        request(json!([task("h", ask, &[])])),
        json!({ "auto_approve": true }),
    )
    .await;
    common::lead_accepts_when_waiting(&t, &mut w, boss, "h", &accept_last("h")).await;
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;
    assert!(w.seen.iter().any(task_is("h", TaskStatus::WaitingAnswer)));
    let detail = detail(&t, &id).await;
    let branch = detail["run"]["branch"].as_str().unwrap();
    assert_eq!(
        git_show(repo.path(), &format!("{branch}:color.txt")),
        "blue"
    );
}

#[tokio::test]
async fn a_reviewer_judges_and_the_issuer_decides() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let critic = t
        .add_team_agent_in("critic", Some("opus"), repo.path())
        .await;
    let mut w = t.watch().await;

    // Haiku directives are the worker's, opus ones the reviewer's (the planner only ever
    // sees the goal inside its plan, where directives are not run).
    let request_review = call(
        "review_request",
        json!({ "task": "g", "reviewer": critic.id }),
    );
    let verdict = call(
        "review_submit",
        json!({ "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}", "review_attempt": "{review_attempt}", "approve": true, "notes": "lgtm" }),
    )
    .replacen("[call ", "[call#mock-opus ", 1);
    let worker = format!(
        "[write#mock-haiku g.txt=v1] {} {verdict}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "wrote g" })
        )
        .replacen("[call ", "[call#mock-haiku ", 1),
    );
    let id = start_run(
        &t,
        boss,
        coder,
        request(json!([task("g", worker, &[])])),
        json!({ "auto_approve": true, "team": [coder, critic.id] }),
    )
    .await;
    // The lead is not handed the report: it asks for the review once the task waits, then
    // accepts the reviewed task.
    common::lead_accepts_when_waiting(&t, &mut w, boss, "g", &request_review).await;
    common::lead_accepts_when_waiting(&t, &mut w, boss, "g", &accept_last("g")).await;
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;
    assert!(w.seen.iter().any(task_is("g", TaskStatus::Reviewing)));
    // Opening the review settled the notice that the task waited to be accepted.
    assert!(
        w.seen.iter().any(|e| matches!(&e.kind,
            EventKind::NoticeRecorded { topic, line, .. }
                if topic.ends_with(":accept") && line.contains("is in review"))),
        "the acceptance notice was settled when the review opened"
    );
    let detail = detail(&t, &id).await;
    assert_eq!(
        detail["tasks"][0]["report"]["review"]
            .as_str()
            .unwrap()
            .split(' ')
            .next(),
        Some("lgtm")
    );
}
#[tokio::test]
async fn a_stale_review_on_the_same_commit_cannot_approve_the_new_contract() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let critic = t
        .add_team_agent_in("critic", Some("opus"), repo.path())
        .await;
    let mut w = t.watch().await;
    let first_verdict = call(
        "review_submit",
        json!({
            "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}",
            "review_attempt": "{review_attempt}", "approve": true, "notes": "first approval"
        }),
    )
    .replacen("[call ", "[call#mock-opus ", 1);
    let worker_goal = format!(
        "[write#mock-haiku g.txt=v1] {} {first_verdict}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "done" })
        )
        .replacen("[call ", "[call#mock-haiku ", 1)
    );
    let mut planned = task("g", worker_goal, &[]);
    planned["spec"]["acceptance"] = json!([has("g.txt", "v1")]);
    let id = start_run(
        &t,
        boss,
        coder,
        request(json!([planned])),
        json!({ "auto_approve": true, "team": [coder, critic.id] }),
    )
    .await;
    let request_review = call(
        "review_request",
        json!({ "task": "g", "reviewer": critic.id, "fresh": false }),
    );
    common::lead_accepts_when_waiting(&t, &mut w, boss, "g", &request_review).await;
    w.until("first review opened", task_is("g", TaskStatus::Reviewing))
        .await;
    w.until("first verdict reported", task_is("g", TaskStatus::Passed))
        .await;
    let first = detail(&t, &id).await["tasks"][0].clone();
    assert_eq!(first["report"]["review_attempt"], 1);
    assert_eq!(first["report"]["review"], "first approval");
    w.find("first reviewer turn ended", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == critic.id)
    }).await;

    // Change the contract without changing the code. On round 2 the same reviewer
    // sends a verdict missing its round, then the previous round's verdict on the same
    // SHA, then its valid verdict. Only the final call may take effect.
    let missing = call(
        "review_submit",
        json!({
            "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}",
            "approve": true, "notes": "missing attempt"
        }),
    )
    .replacen("[call ", "[call#mock-opus ", 1);
    let stale = call(
        "review_submit",
        json!({
            "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}",
            "review_attempt": 1, "approve": true, "notes": "stale approval"
        }),
    )
    .replacen("[call ", "[call#mock-opus ", 1);
    let current = call(
        "review_submit",
        json!({
            "task_id": "{task_id}", "reviewed_sha": "{reviewed_sha}",
            "review_attempt": "{review_attempt}", "approve": true, "notes": "current approval"
        }),
    )
    .replacen("[call ", "[call#mock-opus ", 1);
    let mut spec = first["spec"].clone();
    spec["goal"] = json!(format!("{missing} {stale} {current}"));
    spec["acceptance"] = json!([has("g.txt", "v1"), has("g.txt", "v")]);
    let lead = t.agent(boss).await;
    let o = &t.hub.orchestrator;
    o.call_tool(&lead, "task_update", json!({ "task": "g", "spec": spec }))
        .await
        .unwrap();
    o.call_tool(&lead, "task_verify", json!({ "task": "g" }))
        .await
        .unwrap();
    w.until(
        "second verification finished",
        task_is("g", TaskStatus::Passed),
    )
    .await;
    o.call_tool(
        &lead,
        "review_request",
        json!({ "task": "g", "reviewer": critic.id, "fresh": false }),
    )
    .await
    .unwrap();
    w.until("second review opened", task_is("g", TaskStatus::Reviewing))
        .await;
    w.until("current verdict reported", task_is("g", TaskStatus::Passed))
        .await;
    let second = detail(&t, &id).await["tasks"][0].clone();
    assert_eq!(second["report"]["review_attempt"], 2);
    assert_eq!(
        second["report"]["reviewed_sha"],
        first["report"]["reviewed_sha"]
    );
    assert_eq!(second["report"]["review"], "current approval");
    assert_eq!(second["report"]["checks"].as_array().unwrap().len(), 2);
    let accept = o
        .call_tool(&lead, "task_accept", json!({ "task": "g" }))
        .await
        .unwrap();
    assert_eq!(accept["as"], "verified", "{accept}");
}

#[tokio::test]
async fn reject_then_cancel() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;

    let plan = json!([task("f", goal("[write f.txt=1]", "done"), &[])]);
    let id = start_run(&t, boss, coder, request(plan), json!({})).await;
    w.until(
        "awaiting approval",
        run_status_is(&id, RunStatus::AwaitingApproval),
    )
    .await;

    let resp = t
        .post(
            &format!("/v1/runs/{id}/reject"),
            json!({ "reason": "smaller tasks please" }),
        )
        .await;
    assert_eq!(resp.status(), 200);
    let detail: Value = resp.json().await.unwrap();
    assert_eq!(detail["run"]["status"], "planning");
    assert_eq!(detail["run"]["note"], "smaller tasks please");

    // Short ids work too.
    let short = &id.replace('-', "")[24..];
    let resp = t.post(&format!("/v1/runs/{short}/cancel"), json!({})).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let detail: Value = resp.json().await.unwrap();
    assert_eq!(detail["run"]["status"], "cancelled");
    assert_eq!(
        t.post(&format!("/v1/runs/{id}/approve"), json!({}))
            .await
            .status(),
        409
    );
}
#[tokio::test]
async fn a_hands_off_run_lands_on_main_and_reports_to_the_person() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;

    let close = format!(
        "{} {} {}",
        // Commit messages written to the project's rules.
        call(
            "task_accept",
            json!({ "task": "z", "message": "ledger: add z", "force": true, "reason": "no checks configured" })
        ),
        call(
            "run_land",
            json!({ "mode": "merge", "message": "ledger: land z" })
        ),
        call("run_finish", json!({ "summary": "Added z.txt." }))
    );
    let z = task("z", goal("[write z.txt=zed]", "z done"), &[]);
    let id = start_run(
        &t,
        boss,
        coder,
        request(json!([z])),
        json!({ "policy": { "plan_approval": "auto", "land": "auto", "human_ask": "timeout" } }),
    )
    .await;
    common::lead_accepts_when_waiting(&t, &mut w, boss, "z", &close).await;
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;
    assert!(
        types(&w.seen).contains(&"run.landed"),
        "{:?}",
        types(&w.seen)
    );
    // On main, in the person's (clean) checkout.
    assert_eq!(
        std::fs::read_to_string(repo.path().join("z.txt"))
            .unwrap()
            .trim(),
        "zed"
    );
    let detail = detail(&t, &id).await;
    assert_eq!(detail["run"]["landed"]["mode"], "merge");
    let log = std::process::Command::new("git")
        .args(["log", "--format=%s", "main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&log.stdout);
    assert!(
        log.contains("ledger: add z")
            && log.contains("ledger: land z")
            && !log.contains("crossagents:"),
        "{log}"
    );
    assert_eq!(detail["run"]["summary"], "Added z.txt.");
    // The person gets the lead's summary with the facts.
    let questions: Value = t.get("/v1/questions").await.json().await.unwrap();
    let note = questions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "notice")
        .expect("closing note");
    let text = note["text"].as_str().unwrap();
    assert!(
        text.starts_with("Added z.txt.") && text.contains("已落地到 main"),
        "{text}"
    );
}
