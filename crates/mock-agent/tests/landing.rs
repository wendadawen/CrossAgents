//! Landing after the base branch moved: what main gained is
//! merged into the run branch first; a conflict becomes a task for the run's worker instead
//! of a failed landing.

mod common;

use std::path::Path;

use common::{TestHub, call, git_repo, setup_team, task_is, until_gone};
use crossagents_api_types::TaskStatus;
use serde_json::{Value, json};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The person commits `file` = `text` on main, in their own checkout.
fn commit_on_main(repo: &Path, file: &str, text: &str) {
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "meanwhile on main"]);
}

/// A run whose one task writes a.txt and is accepted by the lead; returns the run id once
/// the task is merged (landing is left to the person).
async fn merged_run(
    t: &TestHub,
    w: &mut common::Watcher,
    boss: crossagents_core::AgentId,
    coder: crossagents_core::AgentId,
) -> String {
    let goal = format!(
        "[write a.txt=from the run] {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "done" })
        )
    );
    let plan = json!([{ "key": "a", "title": "task a", "spec": { "goal": goal } }]);
    let req = format!(
        "Build it. {}",
        call("plan_submit", json!({ "tasks": plan }))
    );
    let resp = t
        .post(
            "/v1/works",
            json!({ "request": req, "planner": boss, "worker": coder, "policy": { "plan_approval": "auto" } }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let run: Value = resp.json().await.unwrap();
    // The lead is not handed the report: it accepts once the task waits for it.
    common::lead_accepts_when_waiting(
        t,
        w,
        boss,
        "a",
        &call(
            "task_accept",
            json!({ "task": "a", "force": true, "reason": "no checks configured" }),
        ),
    )
    .await;
    w.until("a merged", task_is("a", TaskStatus::Merged)).await;
    run["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn main_that_moved_cleanly_is_merged_in_before_landing() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;

    commit_on_main(repo.path(), "b.txt", "from main");
    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let detail: Value = resp.json().await.unwrap();
    assert_eq!(detail["run"]["landed"]["by"], "person", "{detail}");
    // Both sides are on main.
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "from the run"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("b.txt")).unwrap(),
        "from main"
    );
}

#[tokio::test]
async fn a_conflict_with_main_becomes_a_task_and_lands_after_it() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;

    commit_on_main(repo.path(), "a.txt", "from main");
    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let detail: Value = resp.json().await.unwrap();
    assert!(detail["run"]["landed"].is_null(), "{detail}");
    let note = detail["run"]["note"].as_str().unwrap();
    assert!(
        note.contains("#sync-main") && note.contains("a.txt"),
        "{note}"
    );
    // Nothing reached main yet.
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "from main"
    );

    w.until("sync task runs", task_is("sync-main", TaskStatus::Running))
        .await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    let sync = detail["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["key"] == "sync-main")
        .unwrap()
        .clone();
    assert_eq!(sync["issuer"], detail["run"]["planner"]);
    assert!(
        sync["spec"]["goal"]
            .as_str()
            .unwrap()
            .contains("git merge main")
    );
    // Landing waits for it.
    let resp = t.post(&format!("/v1/runs/{id}/land"), json!({})).await;
    assert_eq!(resp.status(), 409);

    // The worker resolves it in the task's worktree (done here by hand), then reports; the
    // lead accepts.
    let worktree = Path::new(sync["worktree"].as_str().unwrap());
    git(worktree, &["merge", "-q", "main"]);
    std::fs::write(worktree.join("a.txt"), "from both").unwrap();
    git(worktree, &["add", "-A"]);
    git(worktree, &["commit", "-q", "-m", "resolve"]);
    let report = call(
        "task_complete",
        json!({ "task_id": sync["id"], "summary": "resolved" }),
    );
    let worker = sync["assignee"].as_str().unwrap();
    let resp = t
        .post(
            &format!("/v1/agents/{worker}/messages"),
            json!({ "text": report }),
        )
        .await;
    assert_eq!(resp.status(), 202);
    common::lead_accepts_when_waiting(
        &t,
        &mut w,
        boss,
        "sync-main",
        &call(
            "task_accept",
            json!({ "task": "sync-main", "force": true, "reason": "no checks configured" }),
        ),
    )
    .await;
    w.until("sync merged", task_is("sync-main", TaskStatus::Merged))
        .await;
    // Resolved: the run no longer says it waits for #sync-main.
    let before: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert!(before["run"]["note"].is_null(), "{before}");

    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    let detail: Value = resp.json().await.unwrap();
    assert_eq!(detail["run"]["landed"]["by"], "person", "{detail}");
    assert!(detail["run"]["note"].is_null(), "{detail}");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "from both"
    );
}

#[tokio::test]
async fn accepting_a_worker_cleans_its_tree_while_the_lead_stays() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    let task = &detail["tasks"][0];
    let worker_tree = Path::new(task["worktree"].as_str().unwrap());
    until_gone(worker_tree).await;
    let lead = t.agent(detail["run"]["planner"].as_str().unwrap()).await;
    assert!(lead.cwd.join("a.txt").exists());
    assert!(lead.archived_at.is_none());
    assert_eq!(detail["run"]["status"], "running");
}

#[tokio::test]
async fn the_landing_commit_is_the_repository_owners() {
    let repo = git_repo();
    git(repo.path(), &["config", "user.name", "Wen"]);
    git(repo.path(), &["config", "user.email", "wen@example.com"]);
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;

    let resp = t
        .post(&format!("/v1/runs/{id}/land"), json!({ "mode": "merge" }))
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());

    // Every commit the run brought is the person's, under the repository's own identity,
    // and none of them credits a tool (no co-author trailers unless the person asks).
    let who = git(
        repo.path(),
        &["log", "--format=%an <%ae> %cn <%ce>", "HEAD", "^HEAD^1"],
    );
    for line in who.lines() {
        assert_eq!(line, "Wen <wen@example.com> Wen <wen@example.com>", "{who}");
    }
    let message = git(repo.path(), &["log", "-1", "--pretty=%B"]);
    assert!(!message.contains("Co-authored-by:"), "{message}");
}

/// A real Hub dispatches a worker and runs its acceptance command through the shell.
async fn verified_task(
    t: &TestHub,
    w: &mut common::Watcher,
    boss: crossagents_core::AgentId,
    coder: crossagents_core::AgentId,
) -> (crossagents_core::Run, crossagents_core::Task) {
    let goal = format!(
        "[write a.txt=from the run] {}",
        call(
            "task_complete",
            json!({ "task_id": "{task_id}", "summary": "done" })
        )
    );
    let plan = json!([{
        "key": "a", "title": "task a", "spec": {
            "goal": goal, "acceptance": ["git grep -q from -- a.txt"]
        }
    }]);
    let resp = t
        .post(
            "/v1/works",
            json!({
                "request": format!("Build it. {}", call("plan_submit", json!({ "tasks": plan }))),
                "planner": boss, "worker": coder, "policy": { "plan_approval": "auto" }
            }),
        )
        .await;
    assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
    let run: crossagents_core::Run = resp.json().await.unwrap();
    w.until("report ready", task_is("a", TaskStatus::Passed))
        .await;
    w.find("worker's reporting turn ended", |e| {
        matches!(e.kind, crossagents_api_types::EventKind::AgentTurnCompleted { id, .. } if id == coder)
    }).await;
    let task = t
        .hub
        .bus
        .store()
        .list_tasks(run.id)
        .await
        .unwrap()
        .remove(0);
    assert!(task.report.checks.iter().all(|check| check.passed()));
    assert!(task.report.receipt.is_some(), "{task:?}");
    (run, task)
}

#[tokio::test]
async fn run_detail_observes_the_same_current_contract_as_acceptance() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let (run, task) = verified_task(&t, &mut w, boss, coder).await;
    let mut run = t.hub.bus.store().get_run(run.id).await.unwrap();
    let lead = t.agent(boss).await;
    let path = format!("/v1/runs/{}", run.id);
    let key = task.id.to_string();
    let tree = task.worktree.as_deref().unwrap();
    let original = task.report.receipt.as_ref().unwrap();
    let current: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(current["task_verification"][key.as_str()], "current");

    // A reviewer inherited from the run affects the contract without modifying the task row.
    assert!(task.reviewer_template.is_none());
    run.config.reviewer = Some(coder);
    t.hub.bus.store().update_run(&run).await.unwrap();
    let stale: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(stale["task_verification"][key.as_str()], "stale");
    let o = &t.hub.orchestrator;
    let refused = o.call_tool(&lead, "task_accept", json!({ "task": "a" })).await.unwrap_err();
    assert!(refused.to_string().contains("verification receipt is missing or stale"), "{refused}");
    run.config.reviewer = None;
    t.hub.bus.store().update_run(&run).await.unwrap();

    std::fs::write(tree.join("late.txt"), "second commit").unwrap();
    git_ok(tree, &["add", "late.txt"]);
    git_ok(tree, &["commit", "-m", "late commit"]);
    let stale: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(stale["task_verification"][key.as_str()], "stale");
    assert_eq!(stale["tasks"][0]["report"]["receipt"]["sha"], original.sha);
    let refused = o.call_tool(&lead, "task_accept", json!({ "task": "a" })).await.unwrap_err();
    assert!(refused.to_string().contains("changed after its checks"), "{refused}");

    std::fs::write(tree.join("crossagents.toml"), "[run]\nchecks = [{ command = 'echo required', level = 'task' }]\n").unwrap();
    let stale: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(stale["task_verification"][key.as_str()], "stale");
    let refused = o.call_tool(&lead, "task_accept", json!({ "task": "a" })).await.unwrap_err();
    let reason = refused.to_string();
    assert!(reason.contains("uncommitted changes since its checks"), "{reason}");
    assert!(reason.contains("effective acceptance commands changed"), "{reason}");
    assert_eq!(t.hub.bus.store().get_task(task.id).await.unwrap().status, TaskStatus::Passed);

    o.call_tool(&lead, "task_verify", json!({ "task": "a" })).await.unwrap();
    w.until("new checks completed", task_is("a", TaskStatus::Passed)).await;
    let verified: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(verified["task_verification"][key.as_str()], "current");
    assert_eq!(verified["tasks"][0]["report"]["receipt"]["commands"], json!(["git grep -q from -- a.txt", "echo required"]));
    assert_ne!(verified["tasks"][0]["report"]["receipt"]["sha"], original.sha);
    let accepted = o.call_tool(&lead, "task_accept", json!({ "task": "a" })).await.unwrap();
    assert_eq!(accepted["as"], "verified");
    let merged: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(merged["task_verification"][key.as_str()], "current");
}

#[tokio::test]
async fn changing_the_contract_invalidates_the_report_even_on_the_same_commit() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let (_, initial) = verified_task(&t, &mut w, boss, coder).await;
    let lead = t.agent(boss).await;
    let worker = t.agent(coder).await;
    let mut spec = initial.spec.clone();
    spec.goal = "retain the file with the specified content".into();
    spec.acceptance.push("git grep -q absent -- a.txt".into());
    spec.max_returns = Some(0);
    let o = &t.hub.orchestrator;
    o.call_tool(&lead, "task_update", json!({ "task": "a", "spec": spec }))
        .await
        .unwrap();
    let changed = t.hub.bus.store().get_task(initial.id).await.unwrap();
    assert!(changed.report.receipt.is_none());
    assert!(changed.report.checks.is_empty());
    assert!(changed.report.verified_sha.is_none());
    assert!(
        o.call_tool(&lead, "task_accept", json!({ "task": "a" }))
            .await
            .is_err()
    );
    o.call_tool(&lead, "task_verify", json!({ "task": "a" }))
        .await
        .unwrap();
    w.until(
        "the new failing command ran",
        task_is("a", TaskStatus::Passed),
    )
    .await;
    let failed = t.hub.bus.store().get_task(initial.id).await.unwrap();
    assert_eq!(failed.report.verified_sha, initial.report.verified_sha);
    assert!(failed.report.checks.iter().any(|check| !check.passed()));
    assert!(
        o.call_tool(&lead, "task_accept", json!({ "task": "a" }))
            .await
            .is_err()
    );

    spec.acceptance[1] = "git grep -q run -- a.txt".into();
    spec.scope.allow.push("a.txt".into());
    spec.result_schema = Some(json!({ "type": "number" }));
    o.call_tool(&lead, "task_update", json!({ "task": "a", "spec": spec }))
        .await
        .unwrap();
    let err = o
        .call_tool(&lead, "task_verify", json!({ "task": "a" }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("result_schema"), "{err}");

    o.call_tool(
        &worker,
        "task_complete",
        json!({
            "task_id": initial.id, "summary": "done", "result": 1
        }),
    )
    .await
    .unwrap();
    w.until("new report ready", task_is("a", TaskStatus::Passed))
        .await;
    let renewed = t.hub.bus.store().get_task(initial.id).await.unwrap();
    assert_eq!(renewed.report.verified_sha, initial.report.verified_sha);
    assert_eq!(renewed.report.checks.len(), 2);
    assert!(renewed.report.checks.iter().all(|check| check.passed()));
    assert_eq!(renewed.report.receipt.as_ref().unwrap().spec, spec);
    let accepted = o
        .call_tool(&lead, "task_accept", json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(accepted["as"], "verified", "{accepted}");
    let merged = t.hub.bus.store().get_task(initial.id).await.unwrap();
    assert_eq!(merged.report.merged_sha, initial.report.verified_sha);
}

fn git_ok(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn restart_hub(t: TestHub) -> TestHub {
    let TestHub {
        hub,
        client,
        paths,
        home,
        permit,
        ..
    } = t;
    hub.shutdown();
    hub.wait().await.unwrap();
    let mut config = crossagents_hub::HubConfig::new(paths.clone(), 0);
    config.plugins = common::mock_plugins();
    config.mcp_command = Some(vec![
        common::crossagents_bin().display().to_string(),
        "mcp".into(),
    ]);
    let hub = crossagents_hub::start(config).await.unwrap();
    let base = format!("http://{}", hub.addr);
    TestHub {
        hub,
        client,
        base,
        paths,
        home,
        permit,
    }
}

#[tokio::test]
async fn a_missing_checkout_requires_actual_integration_even_with_force() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let (run, task) = verified_task(&t, &mut w, boss, coder).await;
    let lead = t.agent(boss).await;
    t.hub.orchestrator.call_tool(&lead, "task_create", json!({
        "tasks": [{ "key": "b", "title": "dependent", "depends_on": ["a"], "spec": { "goal": "wait for a" } }]
    })).await.unwrap();
    let sha = task.report.verified_sha.as_deref().unwrap();
    let tree = task.worktree.as_deref().unwrap();
    git_ok(
        repo.path(),
        &["worktree", "remove", "--force", tree.to_str().unwrap()],
    );
    assert!(!tree.exists());
    let path = format!("/v1/runs/{}", run.id);
    let key = task.id.to_string();
    let detail: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(detail["task_verification"][key.as_str()], "unknown");
    let o = &t.hub.orchestrator;
    for args in [
        json!({ "task": "a" }),
        json!({ "task": "a", "force": true, "reason": "missing checkout" }),
    ] {
        let err = o.call_tool(&lead, "task_accept", args).await.unwrap_err();
        assert!(
            err.to_string()
                .contains("absent from the integration branch"),
            "{err}"
        );
        assert_eq!(
            t.hub.bus.store().get_task(task.id).await.unwrap().status,
            TaskStatus::Passed
        );
    }

    let tasks = t.hub.bus.store().list_tasks(run.id).await.unwrap();
    assert_eq!(
        tasks.iter().find(|task| task.key == "b").unwrap().status,
        TaskStatus::Pending
    );

    // Exact interrupted-acceptance state: Git integrated the verified commit, but the
    // task's persisted status and merge receipt never reached storage.
    git_ok(&lead.cwd, &["merge", "--no-ff", "--no-edit", sha]);
    assert_eq!(git(repo.path(), &["merge-base", &run.branch, sha]), sha);
    let detail: Value = t.get(&path).await.json().await.unwrap();
    assert_eq!(detail["task_verification"][key.as_str()], "current");
    drop(w);
    let t = restart_hub(t).await;
    let lead = t.agent(boss).await;
    let accepted = t
        .hub
        .orchestrator
        .call_tool(&lead, "task_accept", json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(accepted["as"], "verified", "{accepted}");
    let merged = t.hub.bus.store().get_task(task.id).await.unwrap();
    assert_eq!(merged.status, TaskStatus::Merged);
    assert_eq!(merged.report.merged_sha.as_deref(), Some(sha));
    assert_eq!(
        merged.report.merge_base.as_deref(),
        Some(run.branch.as_str())
    );
}

#[tokio::test]
async fn retry_after_persisting_a_forced_merge_keeps_its_actual_commit_and_reason() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let (run, mut task) = verified_task(&t, &mut w, boss, coder).await;
    let lead = t.agent(boss).await;
    let tree = task.worktree.as_deref().unwrap();
    std::fs::write(tree.join("late.txt"), "unverified change").unwrap();
    git_ok(tree, &["add", "-A"]);
    git_ok(tree, &["commit", "-m", "unverified"]);
    let target = git(tree, &["rev-parse", "HEAD"]);
    assert_ne!(task.report.verified_sha.as_deref(), Some(target.as_str()));
    git_ok(&lead.cwd, &["merge", "--no-ff", "--no-edit", &target]);
    // Persist what the real Git merge established, as at the crash boundary before cleanup.
    task.report.merged_sha = Some(target.clone());
    task.report.merge_base = Some(run.branch);
    task.report.forced = Some("issuer accepted the late change".into());
    t.hub.bus.store().update_task(&task).await.unwrap();
    git_ok(
        repo.path(),
        &["worktree", "remove", "--force", tree.to_str().unwrap()],
    );
    drop(w);
    let t = restart_hub(t).await;
    let lead = t.agent(boss).await;
    let accepted = t
        .hub
        .orchestrator
        .call_tool(&lead, "task_accept", json!({ "task": "a" }))
        .await
        .unwrap();
    assert_eq!(accepted["as"], "forced", "{accepted}");
    assert_eq!(accepted["merged_sha"], target);
    let merged = t.hub.bus.store().get_task(task.id).await.unwrap();
    assert_eq!(
        merged.report.forced.as_deref(),
        Some("issuer accepted the late change")
    );
    assert_eq!(merged.status, TaskStatus::Merged);
}

#[tokio::test]
async fn an_inflight_shell_result_cannot_revalidate_an_edited_contract() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let (_, task) = verified_task(&t, &mut w, boss, coder).await;
    let lead = t.agent(boss).await;
    // A portable Git shell alias pins the first verification until the issuer edits the
    // contract. Its marker is in Git's config, outside the committed worktree.
    git_ok(
        repo.path(),
        &[
            "config",
            "alias.gate",
            "!f() { git config crossagents.gate-started yes; i=0; while ! git config --get crossagents.gate-open >/dev/null; do i=$((i+1)); test $i -lt 300 || return 1; sleep 0.1; done; }; f",
        ],
    );
    let o = &t.hub.orchestrator;
    let mut spec = task.spec.clone();
    spec.goal = "retain the file with the specified content".into();
    spec.acceptance = vec!["git gate".into()];
    o.call_tool(&lead, "task_update", json!({ "task": "a", "spec": spec }))
        .await
        .unwrap();
    o.call_tool(&lead, "task_verify", json!({ "task": "a" }))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + common::wait_limit();
    while git(
        repo.path(),
        &["config", "--get", "crossagents.gate-started"],
    ) != "yes"
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "shell gate never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    spec.acceptance = vec!["git grep -q run -- a.txt".into()];
    o.call_tool(&lead, "task_update", json!({ "task": "a", "spec": spec }))
        .await
        .unwrap();
    let refused = o
        .call_tool(
            &lead,
            "task_accept",
            json!({
                "task": "a", "force": true, "reason": "old check running"
            }),
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("still being verified"));
    git_ok(repo.path(), &["config", "crossagents.gate-open", "yes"]);
    w.until(
        "the obsolete verification settles",
        task_is("a", TaskStatus::Passed),
    )
    .await;
    let stale = t.hub.bus.store().get_task(task.id).await.unwrap();
    assert!(stale.report.checks.is_empty());
    assert!(stale.report.receipt.is_none());
    assert!(stale.report.verified_sha.is_none());
    o.call_tool(&lead, "task_verify", json!({ "task": "a" }))
        .await
        .unwrap();
    w.until(
        "the new verification settles",
        task_is("a", TaskStatus::Passed),
    )
    .await;
    let current = t.hub.bus.store().get_task(task.id).await.unwrap();
    assert_eq!(current.report.checks.len(), 1);
    assert_eq!(current.report.checks[0].command, spec.acceptance[0]);
    assert!(current.report.checks[0].passed());
    assert_eq!(current.report.receipt.as_ref().unwrap().spec, spec);
}

#[tokio::test]
async fn merged_tasks_with_a_reverted_net_diff_have_no_pending_delivery() {
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;
    let run = t.hub.bus.store().get_run(id.parse().unwrap()).await.unwrap();
    let lead = t.hub.bus.store().get_agent(run.planner).await.unwrap();
    // Revert the accepted work on the actual integration checkout. The task remains merged.
    git_ok(&lead.cwd, &["restore", "--source", &run.base_branch, "--staged", "--worktree", "--", "."]);
    git_ok(&lead.cwd, &["commit", "-m", "revert integrated changes"]);
    let response = t.post(&format!("/v1/runs/{id}/finish"), json!({"summary":"done"})).await;
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.unwrap();
    assert_eq!(detail["tasks"][0]["status"], "merged");
    assert_eq!(detail["run"]["delivery"]["state"], "no_changes");
    assert!(detail["run"]["pending_since"].is_null());
    let diff: Value = t.get(&format!("/v1/runs/{id}/diff")).await.json().await.unwrap();
    assert_eq!(diff["diff"], "");
    drop(w);
    let t = restart_hub(t).await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(detail["run"]["delivery"]["state"], "no_changes");
    assert_eq!(t.post(&format!("/v1/runs/{id}/land"), json!({})).await.status(), 409);
}

#[tokio::test]
async fn failed_round_with_work_has_a_durable_pending_clock_and_can_land() {
    let repo = git_repo();
    commit_on_main(repo.path(), "crossagents.toml", "[run]\nchecks = ['git grep -q allowed -- a.txt']\n");
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;
    let run_id = id.parse().unwrap();
    let store = t.hub.bus.store();
    let run = store.get_run(run_id).await.unwrap();
    let lead = store.get_agent(run.planner).await.unwrap();
    let result = t.hub.orchestrator.call_tool(&lead, "run_finish", json!({"summary":"check fails"})).await;
    assert!(result.is_err());
    let current: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(current["run"]["delivery"]["verification"], "failed");
    let response = t.post(&format!("/v1/runs/{id}/finish"), json!({"summary":"keep the work"})).await;
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.unwrap();
    assert_eq!(detail["run"]["status"], "failed");
    assert_eq!(detail["run"]["delivery"]["state"], "pending");
    let pending = detail["run"]["pending_since"].as_str().unwrap().to_owned();
    let mut run = store.get_run(run_id).await.unwrap();
    let work_id = run.work_id.unwrap();
    run.note = Some("metadata update".into());
    run.updated_at = chrono::Utc::now() + chrono::Duration::seconds(60);
    store.update_run(&run).await.unwrap();
    drop(w);
    let t = restart_hub(t).await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(detail["run"]["pending_since"], pending);
    let work: Value = t.get(&format!("/v1/works/{work_id}")).await.json().await.unwrap();
    assert_eq!(work["runs"][0]["pending_since"], pending);
    assert_eq!(work["runs"][0]["delivery"], detail["run"]["delivery"]);
    let response = t.post(&format!("/v1/runs/{id}/land"), json!({"mode":"squash"})).await;
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.unwrap();
    assert_eq!(detail["run"]["status"], "failed");
    assert_eq!(detail["run"]["delivery"]["state"], "squashed");
    assert_eq!(detail["run"]["delivery"]["reference"], git(repo.path(), &["rev-parse", "HEAD"]));
    assert_eq!(detail["run"]["delivery"]["verification"], "stale");
    assert!(detail["run"]["pending_since"].is_null());
}

#[tokio::test]
async fn checks_on_an_old_sha_do_not_fail_or_verify_new_round_content() {
    let repo = git_repo();
    commit_on_main(repo.path(), "crossagents.toml", "[run]\nchecks = ['git grep -q allowed -- a.txt']\n");
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;
    let store = t.hub.bus.store();
    let run = store.get_run(id.parse().unwrap()).await.unwrap();
    let lead = store.get_agent(run.planner).await.unwrap();
    assert!(t.hub.orchestrator.call_tool(&lead, "run_finish", json!({"summary":"old check"})).await.is_err());
    let old: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(old["run"]["delivery"]["verification"], "failed");
    std::fs::write(lead.cwd.join("a.txt"), "allowed").unwrap();
    git_ok(&lead.cwd, &["add", "a.txt"]);
    git_ok(&lead.cwd, &["commit", "-m", "fix the check"]);
    let response = t.post(&format!("/v1/runs/{id}/finish"), json!({"summary":"human closes without rechecking"})).await;
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.unwrap();
    assert_eq!(detail["run"]["status"], "completed");
    assert_eq!(detail["run"]["delivery"]["verification"], "stale");
    assert_eq!(detail["run"]["checks_commit"], old["run"]["checks_commit"]);
    assert_ne!(detail["run"]["delivery"]["version"], old["run"]["delivery"]["version"]);
}

#[tokio::test]
async fn plan_pending_clock_is_from_submission_and_survives_restart_and_metadata() {
    use crossagents_core::RunStatus;
    let repo = git_repo();
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut watcher = t.watch().await;
    let request = call("plan_submit", json!({ "tasks": [{"key":"a", "title":"a", "spec":{"goal":"write a"}}] }));
    let response = t.post("/v1/works", json!({"request":request,"planner":boss,"worker":coder,"policy":{"plan_approval":"required"}})).await;
    assert_eq!(response.status(), 201);
    let created: Value = response.json().await.unwrap();
    let id = created["id"].as_str().unwrap();
    watcher.until("plan submitted", common::run_status_is(id, RunStatus::AwaitingApproval)).await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    let since = detail["run"]["pending_since"].as_str().unwrap().to_owned();
    assert!(since.as_str() >= created["created_at"].as_str().unwrap());
    let store = t.hub.bus.store();
    let mut row = store.get_run(id.parse().unwrap()).await.unwrap();
    row.note = Some("metadata".into());
    row.updated_at = chrono::Utc::now() + chrono::Duration::seconds(120);
    store.update_run(&row).await.unwrap();
    drop(watcher);
    let t = restart_hub(t).await;
    let detail: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(detail["run"]["pending_since"], since);
    let response = t.post(&format!("/v1/runs/{id}/reject"), json!({"reason":"revise"})).await;
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.unwrap();
    assert!(detail["run"]["pending_since"].is_null());
}

#[tokio::test]
async fn successful_checks_are_bound_to_their_input_sha_not_the_later_merge() {
    let repo = git_repo();
    commit_on_main(repo.path(), "crossagents.toml", "[run]\nchecks = ['git rev-parse --verify HEAD']\n");
    let (t, boss, coder) = setup_team(repo.path()).await;
    let mut w = t.watch().await;
    let id = merged_run(&t, &mut w, boss, coder).await;
    let store = t.hub.bus.store();
    let run = store.get_run(id.parse().unwrap()).await.unwrap();
    let lead = store.get_agent(run.planner).await.unwrap();
    t.hub.orchestrator.call_tool(&lead, "run_finish", json!({"summary":"checked"})).await.unwrap();
    let checked: Value = t.get(&format!("/v1/runs/{id}")).await.json().await.unwrap();
    assert_eq!(checked["run"]["delivery"]["verification"], "verified");
    assert_eq!(checked["run"]["delivery"]["version"], checked["run"]["checks_commit"]);
    commit_on_main(repo.path(), "b.txt", "new base content");
    let response = t.post(&format!("/v1/runs/{id}/land"), json!({"mode":"merge"})).await;
    assert_eq!(response.status(), 200);
    let merged: Value = response.json().await.unwrap();
    assert_eq!(merged["run"]["delivery"]["state"], "merged");
    assert_eq!(merged["run"]["delivery"]["reference"], git(repo.path(), &["rev-parse", "HEAD"]));
    assert_eq!(merged["run"]["delivery"]["verification"], "stale");
    assert_eq!(merged["run"]["checks_commit"], checked["run"]["checks_commit"]);
}
