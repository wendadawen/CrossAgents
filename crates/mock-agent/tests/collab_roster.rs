//! Work roster edits across actual Hub dispatch, Git and script-driven agent turns.

mod common;

use common::{TestHub, call, git_repo, task_is};
use crossagents_core::{AgentId, ClaimRole, EventKind, Run, Task, TaskStatus};
use serde_json::json;

async fn task(t: &TestHub, run: &Run, key: &str) -> Task {
    t.hub.bus.store().list_tasks(run.id).await.unwrap()
        .into_iter().find(|task| task.key == key).unwrap()
}

async fn restart(t: TestHub) -> TestHub {
    let TestHub { hub, client, paths, home, permit, .. } = t;
    hub.shutdown();
    hub.wait().await.unwrap();
    let mut config = crossagents_hub::HubConfig::new(paths.clone(), 0);
    config.plugins = common::mock_plugins();
    config.mcp_command = Some(vec![common::crossagents_bin().display().to_string(), "mcp".into()]);
    let hub = crossagents_hub::start(config).await.unwrap();
    let base = format!("http://{}", hub.addr);
    TestHub { hub, client, base, paths, home, permit }
}

fn complete(key: &str) -> String {
    format!("[write {key}.txt=done] {}", call("task_complete", json!({
        "task_id": "{task_id}", "summary": format!("wrote {key}")
    })))
}

fn accept(key: &str) -> String {
    call("task_accept", json!({"task": key}))
}

async fn assert_dispatch(t: &TestHub, run: &Run, key: &str, who: AgentId) {
    let task = task(t, run, key).await;
    assert_eq!(task.assignee, Some(who), "{task:?}");
    let card = task.handoffs.last().unwrap();
    assert_eq!(card.to, who);
    let events = t.events("").await;
    let topic = format!("task:{}:dispatch", task.id);
    let expected = format!("#{key} 交给 {}（", card.to_name);
    assert!(events.iter().any(|event| matches!(&event.kind,
        EventKind::NoticeRecorded { id, topic: recorded, line, .. }
            if *id == run.planner && *recorded == topic && line.starts_with(&expected)
    )), "{key} has no matching dispatch notice");
    let seats: Vec<_> = events.iter().filter_map(|event| match &event.kind {
        EventKind::AgentSegmentStarted { id, task_id, role: ClaimRole::Worker, .. }
            if *task_id == task.id => Some(*id),
        _ => None
    }).collect();
    assert_eq!(seats, [who], "{key} worker segments");
}

#[tokio::test]
async fn removed_workers_finish_existing_claims_but_get_no_new_assignment() {
    let repo = git_repo();
    let (t, lead, removed) = common::setup_team(repo.path()).await;
    let current = t.add_team_agent_in("backup", None, repo.path()).await;
    let other_lead = t.add_team_agent_in("other-lead", None, repo.path()).await;
    let namesake = t.add_team_agent_in("coder", None, repo.path()).await;
    let now = chrono::Utc::now();
    t.hub.bus.store().insert_work(&crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: "Other team".into(),
        repo: repo.path().to_path_buf(),
        lead: other_lead.id,
        team: vec![namesake.id],
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    }).await.unwrap();

    let ask = call("task_ask", json!({"task_id": "{task_id}", "question": "Ready to proceed?"}));
    let plan = call("plan_submit", json!({"tasks": [
        {"key":"a", "title":"a", "assignee":"coder", "spec":{
            "goal":ask, "scope":{"allow":["a.txt"]}, "acceptance":["git grep -q done -- a.txt"]
        }},
        {"key":"b", "title":"b", "assignee":"coder", "depends_on":["a"], "spec":{
            "goal":complete("b"), "scope":{"allow":["b.txt"]}, "acceptance":["git grep -q done -- b.txt"]
        }},
        {"key":"c", "title":"c", "depends_on":["a"], "spec":{
            "goal":complete("c"), "scope":{"allow":["c.txt"]}, "acceptance":["git grep -q done -- c.txt"]
        }}
    ]}));
    let mut watch = t.watch().await;
    let run: Run = t.post("/v1/works", json!({
        "request": plan, "planner": lead, "worker": removed, "team": [current.id],
        "auto_approve": true
    })).await.error_for_status().unwrap().json().await.unwrap();
    watch.until("first worker waiting for its answer", task_is("a", TaskStatus::WaitingAnswer)).await;
    let a = task(&t, &run, "a").await;
    let b = task(&t, &run, "b").await;
    let c = task(&t, &run, "c").await;
    assert_eq!(a.assignee, Some(removed));
    assert_eq!((b.status, b.worker_template), (TaskStatus::Pending, Some(removed)));
    assert_eq!((c.status, c.worker_template), (TaskStatus::Pending, None));
    assert_dispatch(&t, &run, "a", removed).await;
    let initial_claim = t.hub.bus.store().claim_of(removed).await.unwrap().unwrap();

    let work_id = run.work_id.unwrap();
    t.client.put(format!("{}/v1/works/{work_id}/team", t.base))
        .bearer_auth(&t.hub.token)
        .json(&json!({"members": [current.id], "worker": current.id}))
        .send().await.unwrap().error_for_status().unwrap();
    watch.find("explicit pending assignment waits for reassignment", |event| matches!(&event.kind,
        EventKind::NoticeRecorded { id, line, .. }
            if *id == lead && line.contains("#b") && line.contains("task_assign")
    )).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));

    // A real Hub restart retains the admission of the existing task. Its issuer can
    // answer the question and the removed worker's original segment can finish.
    drop(watch);
    let t = restart(t).await;
    let mut watch = t.watch().await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    // The old segment answers and writes, but ends twice without reporting and stalls.
    t.send(lead, &call("task_answer", json!({"task":"a", "answer":"[write a.txt=done]"}))).await;
    watch.find("removed worker stalls while still holding its claim", task_is("a", TaskStatus::Stalled)).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));
    let boss = t.agent(lead).await;
    let refused = t.hub.orchestrator.call_tool(&boss, "task_assign", json!({
        "task":"a", "to": removed, "fresh": true
    })).await.unwrap_err();
    assert!(refused.to_string().contains("not on this run's team"), "{refused}");
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim.clone()));

    // The issuer resumes that exact claim instead of starting a new segment.
    t.send(lead, &call("task_assign", json!({
        "task":"a", "to":"coder", "fresh": false, "reason": complete("a")
    }))).await;
    watch.find("resumed worker reports", task_is("a", TaskStatus::Passed)).await;
    assert_eq!(t.hub.bus.store().claim_of(removed).await.unwrap(), Some(initial_claim));
    assert_dispatch(&t, &run, "a", removed).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "a", &accept("a")).await;
    watch.find("automatic task passes", task_is("c", TaskStatus::Passed)).await;
    assert_dispatch(&t, &run, "c", current.id).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "c", &accept("c")).await;
    watch.find("automatic task merged", task_is("c", TaskStatus::Merged)).await;

    let waiting = task(&t, &run, "b").await;
    assert_eq!((waiting.status, waiting.assignee, waiting.worker_template),
        (TaskStatus::Pending, None, Some(removed)));
    assert!(waiting.progress.as_deref().is_some_and(|line| line.contains("task_assign")));
    assert!(waiting.handoffs.is_empty());
    assert!(t.hub.bus.store().claim_of(removed).await.unwrap().is_none());
    assert!(t.hub.bus.store().claim_of(namesake.id).await.unwrap().is_none());

    t.send(lead, &call("task_assign", json!({"task":"b", "to":"backup"}))).await;
    watch.find("reassigned task passes", task_is("b", TaskStatus::Passed)).await;
    assert_dispatch(&t, &run, "b", current.id).await;
    common::lead_accepts_when_waiting(&t, &mut watch, lead, "b", &accept("b")).await;
    watch.find("reassigned task merged", task_is("b", TaskStatus::Merged)).await;
    for key in ["a", "b", "c"] {
        let output = std::process::Command::new("git")
            .current_dir(repo.path()).args(["show", &format!("{}:{key}.txt", run.branch)])
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "done");
    }
}
