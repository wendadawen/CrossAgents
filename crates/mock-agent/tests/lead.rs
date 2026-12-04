//! A Work's lead does the change itself: it works in the run's own
//! checkout, closes with `run_finish`, and the run branch lands without any task.

mod common;

use std::path::Path;

use common::{TestHub, call, git_repo, run_status_is, setup_lead, until_gone};
use crossagents_api_types::{EventKind, RunStatus};
use serde_json::{Value, json};

/// Starts a run led by `boss` with no worker given; returns the run.
async fn start(t: &TestHub, planner: crossagents_core::AgentId, request: String) -> Value {
    let resp = t
        .post(
            "/v1/works",
            json!({ "request": request, "planner": planner }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json().await.unwrap()
}

/// Starts a run whose lead works in the person's own directory.
async fn start_in_place(t: &TestHub, planner: &str, request: String) -> Value {
    let resp = t
        .post(
            "/v1/works",
            json!({ "request": request, "planner": planner, "lead_place": "in_place" }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json().await.unwrap()
}

/// What `git <args>` in `dir` wrote, trimmed.
fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn detail(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap()
}

async fn agent(t: &TestHub, id: &str) -> Value {
    t.get(&format!("/v1/agents/{id}"))
        .await
        .json()
        .await
        .unwrap()
}

/// Waits for a restored lead's checkout to be made again and to hold `file`: restoring
/// publishes the agent, and the checkout is built from that event.
async fn until_back(repo: &Path, dir: &Path, file: &str) {
    let deadline = tokio::time::Instant::now() + common::wait_limit();
    loop {
        if dir.join(file).exists() {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!(
                "{} never came back under {} (repo {})",
                file,
                dir.display(),
                repo.display()
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Starts a run led by a fresh copy of `boss` (archived when the run lands).
async fn start_fresh(t: &TestHub, planner: crossagents_core::AgentId, request: String) -> Value {
    let resp = t
        .post(
            "/v1/works",
            json!({ "request": request, "planner": planner, "fresh": true }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    resp.json().await.unwrap()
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
    let run = start(&t, boss, request).await;
    let id = run["id"].as_str().unwrap().to_owned();
    w.until("run completed", run_status_is(&id, RunStatus::Completed))
        .await;

    // boss led it itself, in the run's checkout rather than the person's (the change is on
    // the run branch only); finishing keeps it there.
    let boss_id = boss.to_string();
    assert_eq!(run["planner"], agent(&t, &boss_id).await["id"], "{run}");
    let retained = agent(&t, &boss_id).await;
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
    let stored: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(
        stored["run"]["checks_state"]["state"], "not_configured",
        "{stored}"
    );
    let open = || async { t.get("/v1/questions").await.text().await.unwrap() };
    assert!(open().await.contains("未执行验证"));
    assert!(open().await.contains("等你落地"));
    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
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
    let id = start(&t, boss, request).await["id"].as_str().unwrap().to_owned();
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
    let run: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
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

    let run = start_in_place(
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
    let lead = agent(&t, &boss).await;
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
    let landed = start_fresh(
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
    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());

    // Landing automatically archives the copied lead and removes its checkout.
    let lead = agent(&t, landed["planner"].as_str().unwrap()).await;
    let lead_id = lead["id"].as_str().unwrap().to_owned();
    let dir = std::path::PathBuf::from(lead["cwd"].as_str().unwrap());
    let branch = landed["branch"].as_str().unwrap().to_owned();
    until_gone(&dir).await;
    assert!(!agent(&t, &lead_id).await["archived_at"].is_null());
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
    until_back(repo.path(), &dir, "one.txt").await;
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
    until_back(repo.path(), &dir, "one.txt").await;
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
