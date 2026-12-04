//! Runs driven by their agents, with mock agents driven by
//! directives: plan → approve → dispatch → the issuer checks → accept / rework / drop.
//!
//! Mock agents act only on directives in what they receive, so each test writes the next
//! agent's step into the message that agent will get: a worker's summary carries the
//! planner's `task_accept`, a question carries the `task_answer`.

mod common;

use std::path::Path;

use common::{TestHub, call, git_repo, run_status_is, setup_lead, setup_team, task_is, types, until_gone};
use common::work::{accept, accept_last, goal, has, request, start_run, task};
use common::git::{text as git_out, text_allow_error};
use crossagents_api_types::{EventKind, RunStatus, TaskStatus};
use crossagents_core::tool_lifecycle::{RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome};
use serde_json::{Value, json};

fn git_show(repo: &Path, spec: &str) -> String {
    text_allow_error(repo, &["show", spec])
}

async fn detail(t: &TestHub, id: &str) -> Value {
    t.run_detail(id).await
}

#[tokio::test]
async fn the_planner_accepts_what_workers_report() {
    let (repo, t, boss, coder, mut w) = common::work::fresh_team().await;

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
    let agents: Value = t.get_json("/v1/agents").await;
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
    t.post_expect(&format!("/v1/runs/{id}/approve"), json!({}), 200).await;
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
    let agents: Value = t.get_json("/v1/agents").await;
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
    let (repo, t, boss, coder, mut w) = common::work::fresh_team().await;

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
    let (repo, t, boss, coder, mut w) = common::work::fresh_team().await;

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
        json!({ "task": "g", "reviewer": critic.id, "fresh": true }),
    );
    common::lead_accepts_when_waiting(&t, &mut w, boss, "g", &request_review).await;
    w.until("first review opened", task_is("g", TaskStatus::Reviewing))
        .await;
    w.until("first verdict reported", task_is("g", TaskStatus::Passed))
        .await;
    let first = detail(&t, &id).await["tasks"][0].clone();
    assert_eq!(first["report"]["review_attempt"], 1);
    assert_eq!(first["report"]["review"], "first approval");
    w.find("first reviewer turn ended", common::agent_completed(critic.id)).await;
    let first_checkout = Path::new(first["report"]["review_workspace"].as_str().unwrap());
    let worker_checkout = Path::new(first["worktree"].as_str().unwrap());
    let verified = first["report"]["verified_sha"].as_str().unwrap();
    assert_ne!(first_checkout, worker_checkout);
    assert_eq!(first["report"]["reviewed_sha"], verified);
    assert_eq!(first["report"]["receipt"]["sha"], verified);
    assert_eq!(first["report"]["receipt"]["spec"], first["spec"]);
    assert_eq!(git_out(worker_checkout, &["rev-parse", "HEAD"]), verified);
    let first_session = w.seen.iter().find_map(|e| match &e.kind {
        EventKind::AgentMcpExecution { key, tool, lifecycle: ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded { evidence: SuccessEvidence::McpResult }
        } } if key.request.agent_id == critic.id && tool == "review_submit" => key.request.session_instance_id,
        _ => None,
    }).expect("the first verdict came from a real reviewer session");
    until_gone(first_checkout).await;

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
    t.execute_tool(&lead, "task_update", json!({ "task": "g", "spec": spec }))
        .await
        .unwrap();
    let changed = detail(&t, &id).await["tasks"][0].clone();
    assert!(changed["report"]["receipt"].is_null());
    assert!(changed["report"]["review"].is_null());
    t.execute_tool(&lead, "task_verify", json!({ "task": "g" }))
        .await
        .unwrap();
    w.until(
        "second verification finished",
        task_is("g", TaskStatus::Passed),
    )
    .await;
    let second_review_start = w.seen.len();
    t.execute_tool(
        &lead,
        "review_request",
        json!({ "task": "g", "reviewer": critic.id, "fresh": true }),
    )
    .await
    .unwrap();
    w.until("second review opened", task_is("g", TaskStatus::Reviewing))
        .await;
    w.until("current verdict reported", task_is("g", TaskStatus::Passed))
        .await;
    w.until("second reviewer turn ended", common::agent_completed(critic.id)).await;
    let verdicts: Vec<_> = w.seen[second_review_start..].iter().filter_map(|e| match &e.kind {
        EventKind::AgentMcpExecution { key, tool, lifecycle: ToolLifecycle::Terminal { outcome } }
            if key.request.agent_id == critic.id && tool == "review_submit" => Some((key.request.session_instance_id, *outcome)),
        _ => None,
    }).collect();
    let outcomes: Vec<_> = verdicts.iter().map(|(_, outcome)| *outcome).collect();
    assert_eq!(outcomes, [
        ToolOutcome::Refused { evidence: RefusalEvidence::McpBusinessRefused },
        ToolOutcome::Refused { evidence: RefusalEvidence::McpBusinessRefused },
        ToolOutcome::Succeeded { evidence: SuccessEvidence::McpResult },
    ]);
    // The mock ACP driver uses a fixed vendor session id. The Hub's physical session
    // identity proves that all second-round calls came from a new session of this reviewer.
    let second_session = verdicts[0].0.expect("second-round reviewer session");
    assert_ne!(second_session, first_session);
    assert!(verdicts.iter().all(|(session, _)| *session == Some(second_session)));
    let second = detail(&t, &id).await["tasks"][0].clone();
    assert_eq!(second["report"]["review_attempt"], 2);
    assert_eq!(
        second["report"]["reviewed_sha"],
        first["report"]["reviewed_sha"]
    );
    assert_eq!(second["report"]["review"], "current approval");
    assert_eq!(second["report"]["checks"].as_array().unwrap().len(), 2);
    assert_eq!(second["report"]["receipt"]["sha"], verified);
    assert_eq!(second["report"]["receipt"]["spec"], second["spec"]);
    let second_checkout = Path::new(second["report"]["review_workspace"].as_str().unwrap());
    assert_ne!(second_checkout, first_checkout);
    assert_ne!(second_checkout, worker_checkout);
    assert_eq!(git_out(worker_checkout, &["rev-parse", "HEAD"]), verified);
    until_gone(second_checkout).await;
    let accept = t
        .execute_tool(&lead, "task_accept", json!({ "task": "g" }))
        .await
        .unwrap();
    assert_eq!(accept["as"], "verified", "{accept}");
    assert_eq!(accept["merged_sha"], verified);
}

#[tokio::test]
async fn reject_then_cancel() {
    let (_repo, t, boss, coder, mut w) = common::work::fresh_team().await;

    let plan = json!([task("f", goal("[write f.txt=1]", "done"), &[])]);
    let id = start_run(&t, boss, coder, request(plan), json!({})).await;
    w.until(
        "awaiting approval",
        run_status_is(&id, RunStatus::AwaitingApproval),
    )
    .await;

    let detail: Value = t.post_json_expect(
            &format!("/v1/runs/{id}/reject"),
            json!({ "reason": "smaller tasks please" }), 200).await;
    assert_eq!(detail["run"]["status"], "planning");
    assert_eq!(detail["run"]["note"], "smaller tasks please");

    // Short ids work too.
    let short = &id.replace('-', "")[24..];
    let detail: Value = t.post_json_expect(&format!("/v1/runs/{short}/cancel"), json!({}), 200).await;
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
    let (repo, t, boss, coder, mut w) = common::work::fresh_team().await;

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
    let landed_sha = git_out(repo.path(), &["rev-parse", "refs/heads/main"]);
    assert_eq!(detail["run"]["landed"]["reference"], landed_sha);
    assert_eq!(detail["run"]["delivery"], json!({
        "state": "merged", "target": "main", "reference": landed_sha,
        "version": landed_sha, "verification": "unverified"
    }));
    assert!(w.seen.iter().any(|e| matches!(&e.kind,
        EventKind::RunLanded { id: run_id, landing }
            if run_id.to_string() == id && landing.reference == landed_sha
    )));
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
    w.find("closing note stored", |e| matches!(&e.kind,
        EventKind::HumanAsked { item } if item.run_id.is_some_and(|run_id| run_id.to_string() == id)
            && item.kind == crossagents_core::HumanItemKind::Notice
    )).await;
    let questions: Value = t.get_json("/v1/questions").await;
    let note = questions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "notice" && i["run_id"] == id)
        .expect("closing note");
    let text = note["text"].as_str().unwrap();
    assert!(
        text.starts_with("Added z.txt.")
            && text.contains(&format!("已合并到 main（{landed_sha}）"))
            && text.contains("验收：未执行验证"),
        "{text}"
    );
}

#[tokio::test]
async fn the_lead_changes_the_run_branch_and_it_lands() {
    let repo = git_repo();
    let (t, boss) = setup_lead(repo.path()).await;
    let mut w = t.watch().await;

    let request = format!(
        "Add notes. [write notes.txt=from the lead] {}",
        call(
            "run_finish",
            json!({ "summary": "added notes", "message": "docs: add notes" })
        )
    );
    let run = common::work::start_lead(&t, boss, request).await;
    let id = run["id"].as_str().unwrap().to_owned();
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;

    // boss led it itself, in the run's checkout rather than the person's (the change is on
    // the run branch only); finishing keeps it there.
    let boss_id = boss.to_string();
    assert_eq!(run["planner"], common::work::agent_json(&t, &boss_id).await["id"], "{run}");
    let retained = common::work::agent_json(&t, &boss_id).await;
    assert!(retained["archived_at"].is_null());
    let checkout = std::path::PathBuf::from(retained["cwd"].as_str().unwrap());
    assert!(checkout.join("notes.txt").exists());
    assert_ne!(checkout, repo.path());
    // With no worker given, tasks would go to copies of the lead: no teammates listed.
    assert_eq!(run["config"]["team"], json!([]), "{run}");
    assert!(!repo.path().join("notes.txt").exists());

    // The project declares no checks: the lead is told so up front, and the run says it was
    // not verified rather than passing.
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let output = w.output();
    assert!(
        output.contains("checks: none declared in crossagents.toml"),
        "{output}"
    );
    assert!(
        output.contains("not configured in crossagents.toml"),
        "{output}"
    );
    let stored: Value = t.run_detail(&id).await;
    assert_eq!(
        stored["run"]["checks_state"]["state"], "not_configured",
        "{stored}"
    );
    let open = || async { t.get("/v1/questions").await.text().await.unwrap() };
    assert!(open().await.contains("未执行验证"));
    assert!(open().await.contains("等你落地"));
    t.post_expect(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }), 200).await;
    // Landed: the note asking for it is cleared.
    assert!(!open().await.contains("等你落地"));
    assert_eq!(
        std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(),
        "from the lead"
    );
    let log = std::process::Command::new("git")
        .args(["log", "--format=%s", "-3"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&log.stdout).contains("docs: add notes"),
        "{}",
        String::from_utf8_lossy(&log.stdout)
    );
}

#[tokio::test]
async fn the_projects_checks_hold_back_run_finish() {
    let repo = git_repo();
    std::fs::write(
        repo.path().join("crossagents.toml"),
        r#"[run]
checks = ["npm test", "git ls-files --error-unmatch ok.txt", "npm test"]
timeout_secs = 15
[run.env]
OUTPUT_DIR = "{checkout}/out"
[resources]
assets = { path = "{checkout}/out" }
"#,
    )
    .unwrap();
    std::fs::write(
        repo.path().join("package.json"),
        r#"{"scripts":{"test":"node nested.cjs"}}"#,
    )
    .unwrap();
    let script = format!(
        "const p = require('node:child_process').spawnSync({}, ['exec', '--resource', 'assets', '--timeout', '2s', '--', 'node', '-e', 'console.log(\"nested acceptance passed\")'], {{stdio: 'inherit'}}); process.exit(p.status ?? 1);",
        serde_json::to_string(&common::crossagents_bin()).unwrap()
    );
    std::fs::write(repo.path().join("nested.cjs"), script).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "checks"]);
    let (t, boss) = setup_lead(repo.path()).await;
    let mut w = t.watch().await;

    // The first close is refused (no ok.txt yet); after the fix the second goes through.
    let finish = call(
        "run_finish",
        json!({ "summary": "added notes", "message": "docs: add notes" }),
    );
    let request = format!("Add notes. [write notes.txt=x] {finish} [write ok.txt=yes] {finish}");
    let id = common::work::start_lead(&t, boss, request).await["id"].as_str().unwrap().to_owned();
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;
    w.until("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let output = w.output();
    // The lead was told up front, and the refusal carried the failing command.
    assert!(output.contains("checks (crossagents.toml)"), "{output}");
    assert!(output.contains("project env: OUTPUT_DIR="), "{output}");
    assert!(output.contains("(crossagents.toml)"), "{output}");
    assert!(
        output.contains("checks (crossagents.toml) failed"),
        "{output}"
    );
    assert!(output.contains("ok.txt"), "{output}");
    let run: Value = t.run_detail(&id).await;
    let checks = run["run"]["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 3, "{run}");
    assert!(
        checks.iter().all(|check| {
            serde_json::from_value::<crossagents_core::CheckResult>(check.clone())
                .unwrap()
                .passed()
        }),
        "{run}"
    );
    assert!(
        checks[0]["output"]
            .as_str()
            .unwrap()
            .contains("nested acceptance passed")
    );
    assert!(
        checks[2]["output"]
            .as_str()
            .unwrap()
            .contains("nested acceptance passed")
    );
    assert_eq!(run["run"]["checks_state"]["state"], "ran", "{run}");
    let human = t.get("/v1/questions").await.text().await.unwrap();
    assert!(
        human.contains("验收（crossagents.toml）：3/3 通过"),
        "{human}"
    );
}
fn branches(repo: &Path) -> String {
    let out = std::process::Command::new("git")
        .args(["branch", "--list"])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// with the lead working in place, the session, the directory, the
/// branch and the staging area are the person's own, and stay as they are. The hub makes no
/// branch, commits nothing and touches no index.
#[tokio::test]
async fn a_lead_in_place_keeps_the_directory_branch_and_index_as_they_are() {
    let repo = git_repo();
    // What the person had staged, and what they edited and left uncommitted.
    std::fs::write(repo.path().join("staged.txt"), "staged\n").unwrap();
    git_out(repo.path(), &["add", "staged.txt"]);
    std::fs::write(repo.path().join("README.md"), "edited by the person\n").unwrap();
    let head = git_out(repo.path(), &["rev-parse", "HEAD"]);
    let (t, boss) = setup_lead(repo.path()).await;
    let boss = boss.to_string();
    let mut w = t.watch().await;

    let run = common::work::start_in_place(
        &t,
        &boss,
        format!(
            "Add notes. [write notes.txt=from the lead] {}",
            call("run_finish", json!({ "summary": "added notes" }))
        ),
    )
    .await;
    let id = run["id"].as_str().unwrap().to_owned();
    // The four meanings, kept apart: where the lead works, what the workspace is, whose it
    // is, and what happens to it.
    assert_eq!(run["mode"]["lead"], "in_place", "{run}");
    assert_eq!(run["mode"]["vcs"], "git", "{run}");
    assert_eq!(run["mode"]["owner"], "person", "{run}");
    assert_eq!(run["mode"]["retain"], "keep", "{run}");
    assert_eq!(run["branch"], "", "no branch of the hub's: {run}");
    assert_eq!(run["base_branch"], "main", "{run}");
    assert_eq!(run["planner"], boss, "the lead is the agent itself: {run}");

    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;

    // The lead's own directory: same session, same place.
    let lead = common::work::agent_json(&t, &boss).await;
    assert_eq!(lead["id"], boss);
    assert!(lead["archived_at"].is_null());
    assert!(
        !lead["cwd"].as_str().unwrap().contains("worktrees"),
        "the lead stayed in the person's directory: {lead}"
    );
    // Nothing on the branch, in the index or in the tree was moved by the hub.
    assert_eq!(
        git_out(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
    assert_eq!(git_out(repo.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git_out(repo.path(), &["diff", "--cached", "--name-only"]),
        "staged.txt",
        "the person's staging area is theirs"
    );
    assert_eq!(
        git_out(repo.path(), &["diff", "--name-only"]),
        "README.md",
        "the person's uncommitted edit is theirs"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("staged.txt")).unwrap(),
        "staged\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
        "edited by the person\n"
    );
    // The work is in that very directory, and no run branch was made for it.
    assert_eq!(
        std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(),
        "from the lead"
    );
    let all = branches(repo.path());
    assert_eq!(all.trim(), "* main", "{all}");
    let stored = detail(&t, &id).await;
    assert_eq!(
        stored["run"]["checks_state"]["state"], "not_configured",
        "{stored}"
    );
    let human = t.get("/v1/questions").await.text().await.unwrap();
    assert!(human.contains("改动已直接写在"), "{human}");
}
#[tokio::test]
async fn archiving_the_lead_clears_its_checkout_and_restoring_brings_it_back() {
    let repo = git_repo();
    let (t, boss) = setup_lead(repo.path()).await;
    let mut w = t.watch().await;

    // A fresh copied lead works in the run's checkout and is archived automatically on land.
    let landed = common::work::start_fresh(
        &t,
        boss,
        format!(
            "One. [write one.txt=1] {}",
            call("run_finish", json!({ "summary": "ok" }))
        ),
    )
    .await;
    let id = landed["id"].as_str().unwrap().to_owned();
    w.until(
        "landed run completed",
        run_status_is(&id, RunStatus::Completed),
    )
    .await;
    t.post_expect(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }), 200).await;

    // Landing automatically archives the copied lead and removes its checkout.
    let lead = common::work::agent_json(&t, landed["planner"].as_str().unwrap()).await;
    let lead_id = lead["id"].as_str().unwrap().to_owned();
    let dir = std::path::PathBuf::from(lead["cwd"].as_str().unwrap());
    let branch = landed["branch"].as_str().unwrap().to_owned();
    until_gone(&dir).await;
    assert!(!common::work::agent_json(&t, &lead_id).await["archived_at"].is_null());
    // Whether the branch went with the checkout is `lead_left`'s call, and it races the
    // landing: a landed run's branch goes, one read before the landing may stay. Drop it
    // here so the restore is the same either way: built from the base.
    let _ = std::process::Command::new("git")
        .args(["branch", "-D", &branch])
        .current_dir(repo.path())
        .output();

    let archive_path = format!("/v1/agents/{lead_id}/archive");
    let archive = |on: bool| t.post(&archive_path, json!({ "archived": on }));
    // Restored, it gets its checkout back, from the base the run landed on.
    assert_eq!(archive(false).await.status(), 200);
    common::git::until_back(repo.path(), &dir, "one.txt").await;
    // What a cargo build there left in the checkout's own build directory
    // (`<run>/targets/integration`).
    let target = dir.parent().unwrap().join("targets").join("integration");
    std::fs::create_dir_all(target.join("debug")).unwrap();

    assert_eq!(archive(true).await.status(), 200);
    // Landed: nothing waits on the branch, so it goes with the checkout, build directory
    // and all.
    until_gone(&target).await;
    assert!(!dir.exists());
    assert!(
        !branches(repo.path()).contains(&branch),
        "{}",
        branches(repo.path())
    );

    let from = w.seen.len();
    assert_eq!(archive(false).await.status(), 200);
    common::git::until_back(repo.path(), &dir, "one.txt").await;
    // Landed or not, the person is told the run's code was not checked out again: a landing
    // does not prove the base still has it.
    w.until("told the code was rebuilt from the base", |e| {
        matches!(&e.kind, EventKind::AgentWarning { id, message }
            if id.to_string() == lead_id && message.contains("原执行代码没有恢复") && message.contains("没有核对"))
    })
    .await;
    let rebuilt_once = w.seen[from..]
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::AgentWarning { message, .. } if message.contains("原执行代码没有恢复")))
        .count();
    assert_eq!(rebuilt_once, 1);
}
