//! A work's rounds have one order: the store, not the `run.created` snapshot.
//!
//! Creating a run publishes `run.created` before the run is placed in its work, so that
//! event's `work_id` stays null. `run_next` then adds the next round to the work. The
//! transcript, including a later page and a hub that folded the log again from scratch,
//! numbers both rounds from the store. Deleting a round keeps its place, so the one after
//! it does not reuse the number.

use crossagents_core::{EventKind, LeadPlace, RunConfig, RunPolicy};
use crossagents_orchestrator::NewRun;
use crossagents_hub::HubConfig;
use reqwest::Client;
use serde_json::{Value, json};

use super::{RoundHub, TestHub};

/// A real stream-json subprocess emits the same failed-result envelope as a gateway 503.
/// The hub's durable turn and live inbox are independent of the still-open round.
#[tokio::test]
async fn execution_activity_follows_failed_requests_and_live_teammates() {
    use crossagents_core::{
        Agent, AgentStatus, HumanItem, HumanItemKind, HumanItemStatus, RunStatus, StopReason, Task,
        TaskId,
    };
    use std::time::Duration;

    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("release");
    let script = r#"
import json, os, sys, time
if '--version' in sys.argv:
    print('2.1.317 (Claude Code)')
    sys.exit(0)
for line in sys.stdin:
    message = json.loads(line)
    if message['type'] == 'control_request':
        print(json.dumps({'type':'control_response','response':{'subtype':'success','request_id':message['request_id'],'response':{}}}), flush=True)
    elif message['type'] == 'user':
        if 'hold-gate' in json.dumps(message):
            deadline = time.monotonic() + 30
            while not os.path.exists(sys.argv[1]) and time.monotonic() < deadline:
                time.sleep(0.02)
            result = {'type':'result','subtype':'success','is_error':False,'result':'done'}
        else:
            result = {'type':'result','subtype':'success','is_error':True,'result':'503 Service Unavailable'}
        print(json.dumps(result), flush=True)
"#;
    let fixture = crossagents_plugins::PluginConfig {
        models: vec!["haiku".into()],
        native_command: vec![
            "python3".into(),
            "-u".into(),
            "-c".into(),
            script.into(),
            release.display().to_string(),
        ],
        driver: Some(crossagents_core::DriverKind::ClaudeNative),
        ..Default::default()
    };
    let t = TestHub::start_with(|config| {
        config
            .plugins
            .insert("activity-fixture".into(), fixture.clone());
    })
    .await;
    let create = |name: &str| {
        let request = t.post("/v1/team-agents").json(
            &json!({"name":name,"plugin":"activity-fixture","model":"haiku","cwd":t._home.path()}),
        );
        async move {
            request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Agent>()
                .await
                .unwrap()
        }
    };
    let lead = create("activity-lead").await;
    let worker = create("activity-worker").await;
    let store = t.hub.bus.store().clone();
    let mut run = t
        .hub
        .orchestrator
        .create_run_with_choice(
            NewRun {
                request: "Gateway failure requested".into(),
                title: Some("Execution activity".into()),
                team_permission: None,
                planner: lead.id,
                config: RunConfig {
                    worker: worker.id,
                    reviewer: None,
                    auto_approve: false,
                    max_attempts: 3,
                    team: vec![worker.id],
                    policy: RunPolicy::default(),
                },
                repo: None,
                base_branch: None,
                lead_place: LeadPlace::InPlace,
                attachments: vec![],
            },
            None,
            false,
        )
        .await
        .unwrap();
    let path = format!("/v1/runs/{}", run.id);
    let work_path = format!("/v1/works/{}", run.work_id.unwrap());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let events = store.events_since(0, 5000).await.unwrap();
        let completed = events.iter().find(|e| matches!(e.kind, EventKind::AgentTurnCompleted { id, stop_reason: StopReason::Error, .. } if id == lead.id));
        let idle = events.iter().find(|e| matches!(e.kind, EventKind::AgentStatusChanged { id, to: AgentStatus::Idle, .. } if id == lead.id));
        if let (Some(completed), Some(idle)) = (completed, idle) {
            assert!(completed.seq < idle.seq);
            assert!(events.iter().any(|e| matches!(&e.kind, EventKind::AgentError { id, message } if *id == lead.id && message.contains("503"))));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "lead did not emit failed turn then idle: {events:?}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    run = store.get_run(run.id).await.unwrap();
    run.status = RunStatus::Running;
    store.update_run(&run).await.unwrap();
    let get = |path: String| {
        let request = t.get(&path);
        async move {
            request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    assert_eq!(get(path.clone()).await["activity"], "stalled");
    assert_eq!(
        get(work_path.clone()).await["rounds"][0]["activity"],
        "stalled"
    );
    run.config.policy.continuation = Some(crossagents_core::policy::ContinuationPolicy {
        max_attempts: 3,
        interval_seconds: 3600,
    });
    store.update_run(&run).await.unwrap();
    assert_eq!(get(path.clone()).await["activity"], "retrying");
    run.continuation = Some(Box::new(crossagents_core::ContinuationState {
        owner: lead.id,
        phase: "exhausted".into(),
        next_step: "wait for a person".into(),
        attempts: 3,
        next_at: None,
        last_attempt_at: None,
        delivery_error: None,
        exhausted_notified: true,
        delivery_error_notified: false,
        health: Default::default(),
    }));
    store.update_run(&run).await.unwrap();
    assert_eq!(get(path.clone()).await["activity"], "stalled");
    run.config.policy.continuation = None;
    run.continuation = None;
    store.update_run(&run).await.unwrap();

    let task_id = TaskId::new();
    let now = chrono::Utc::now();
    let task: Task = serde_json::from_value(json!({
        "id":task_id,"run_id":run.id,"key":"worker","title":"worker","spec":{"goal":"hold"},
        "issuer":lead.id,"assignee":worker.id,"status":"running","attempts":1,"created_at":now,"updated_at":now,
    })).unwrap();
    store.insert_task(&task).await.unwrap();
    assert!(
        store
            .claim_agent(&crossagents_core::AgentClaim::new(
                worker.id,
                run.id,
                Some(task_id),
                crossagents_core::ClaimRole::Worker,
                false
            ))
            .await
            .unwrap()
            .is_none()
    );
    let stalled = get(path.clone()).await;
    assert_eq!(stalled["activity"], "stalled");
    assert_eq!(stalled["task_activity"][task_id.to_string()], "stalled");
    t.post(&format!("/v1/agents/{}/messages", worker.id))
        .json(&json!({"text":"hold-gate"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let detail = get(path.clone()).await;
        if detail["activity"] == "working" {
            assert_eq!(detail["task_activity"][task_id.to_string()], "working");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker did not become active: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(
        get(work_path.clone()).await["rounds"][0]["activity"],
        "working"
    );
    let roster = get("/v1/agents".into()).await;
    let roster = roster["agents"].as_array().unwrap();
    let lead_entry = roster
        .iter()
        .find(|entry| entry["id"] == lead.id.to_string())
        .unwrap();
    assert_eq!(lead_entry["delivery"]["state"], "idle");
    let worker_entry = roster
        .iter()
        .find(|entry| entry["id"] == worker.id.to_string())
        .unwrap();
    assert!(matches!(
        worker_entry["delivery"]["state"].as_str(),
        Some("turn" | "starting")
    ));
    let transcript = get(format!("/v1/agents/{}/transcript", lead.id)).await;
    assert!(
        transcript["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"] == "turn"
                && entry["stop_reason"] == "error"
                && entry.to_string().contains("503 Service Unavailable"))
    );
    let question = HumanItem {
        id: "activity-question".into(),
        kind: HumanItemKind::Question,
        from: worker.id,
        run_id: Some(run.id),
        task_id: Some(task_id),
        text: "Approve?".into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: now,
    };
    store.put_human_item(&question).await.unwrap();
    t.hub
        .bus
        .publish(EventKind::HumanAsked { item: question })
        .await
        .unwrap();
    assert_eq!(get(path.clone()).await["activity"], "waiting_human");
    assert_eq!(
        get(work_path.clone()).await["rounds"][0]["activity"],
        "waiting_human"
    );
    std::fs::write(&release, "done").unwrap();
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    let mut config = HubConfig::new(t.paths, 0);
    config.plugins.insert("activity-fixture".into(), fixture);
    let restarted = crossagents_hub::start(config).await.unwrap();
    let restored = RoundHub::from_parts(restarted, Client::new());
    // Recovery can briefly send a notice to the lead; once it settles, the open question is
    // still authoritative in both snapshots, without replaying the failed model request.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let detail = restored.get(&path).await;
        if detail["activity"] == "waiting_human" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "recovered run did not settle: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(
        restored.get(&work_path).await["rounds"][0]["activity"],
        "waiting_human"
    );
    restored.hub.shutdown();
    restored.hub.wait().await.unwrap();
}

/// A finished round with deliberately dropped tasks remains completed after a hub restart.
/// This exercises the lead's landing and closing protocol on a real Git worktree.
#[tokio::test]
async fn landed_round_with_dropped_tasks_and_no_hub_checks_is_completed() {
    use crossagents_core::{ChecksState, Run, RunStatus, Task, TaskId, TaskStatus};

    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "claude".into(),
            crossagents_plugins::PluginConfig {
                native_command: vec!["crossagents-test-no-such-cli".into()],
                ..Default::default()
            },
        );
    })
    .await;
    let repo = tempfile::tempdir().unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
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
    };
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["config", "user.name", "Test"]);
    git(repo.path(), &["config", "user.email", "test@example.com"]);
    git(repo.path(), &["commit", "--allow-empty", "-m", "start"]);

    let agent: crossagents_core::Agent = t
        .post("/v1/team-agents")
        .json(&json!({"name": "round-lead", "plugin": "claude", "cwd": repo.path()}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let run: Run = t
        .post("/v1/works")
        .json(&json!({
            "request": "Deliver eight tasks and drop the other two",
            "planner": agent.id,
            "policy": {"land": "auto"}
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let work_id = run.work_id.unwrap();
    let store = t.hub.bus.store().clone();
    let lead = store.get_agent(run.planner).await.unwrap();
    assert_eq!(git(&lead.cwd, &["branch", "--show-current"]), run.branch);

    // Materialize the eight accepted tasks' work and seed their terminal records. Two
    // remaining results are discarded through the same lead tool used in actual rounds.
    for index in 0..10 {
        let key = format!("task-{index}");
        let status = if index < 8 {
            std::fs::write(lead.cwd.join(format!("{key}.txt")), &key).unwrap();
            TaskStatus::Merged
        } else {
            TaskStatus::Passed
        };
        let now = chrono::Utc::now();
        let task: Task = serde_json::from_value(json!({
            "id": TaskId::new(), "run_id": run.id, "key": key, "title": key,
            "spec": {"goal": key}, "issuer": lead.id, "status": status,
            "attempts": 1, "created_at": now, "updated_at": now
        }))
        .unwrap();
        store.insert_task(&task).await.unwrap();
    }
    git(&lead.cwd, &["add", "-A"]);
    git(&lead.cwd, &["commit", "-m", "eight accepted tasks"]);

    let session = t.hub.issue_agent_token(lead.id).await;
    let live = RoundHub::from_parts(t.hub, t.client);
    let paths = t.paths;
    let _home = t._home;
    for index in 8..10 {
        let dropped = live
            .send(
                "POST",
                "/v1/me/tools/task_drop",
                Some(json!({"task": format!("task-{index}"), "reason": "user dropped"})),
                &session,
            )
            .await;
        assert_eq!(dropped["task"]["status"], "cancelled");
    }
    let landed = live
        .send("POST", "/v1/me/tools/run_land", Some(json!({})), &session)
        .await;
    assert!(!landed["landed"].is_null(), "{landed}");
    assert!(
        landed["checks"]
            .as_str()
            .unwrap()
            .contains("nothing was verified")
    );
    assert!(repo.path().join("task-7.txt").exists());
    let finished = live
        .send(
            "POST",
            "/v1/me/tools/run_finish",
            Some(json!({"summary": "Eight accepted, two dropped"})),
            &session,
        )
        .await;
    assert_eq!(finished["status"], "completed");
    assert_eq!(finished["landed"], landed["landed"]);
    assert!(
        finished["checks"]
            .as_str()
            .unwrap()
            .contains("nothing was verified")
    );

    let token = live.token.clone();
    let client = live.client.clone();
    live.hub.shutdown();
    live.hub.wait().await.unwrap();
    let hub = crossagents_hub::start(HubConfig::new(paths, 0))
        .await
        .unwrap();
    let live = RoundHub {
        base: format!("http://{}", hub.addr),
        token,
        client,
        hub,
    };
    let detail: crossagents_api_types::RunDetail =
        serde_json::from_value(live.get(&format!("/v1/runs/{}", run.id)).await).unwrap();
    assert_eq!(detail.run.status, RunStatus::Completed);
    assert!(detail.run.landed.is_some());
    let delivery = detail.run.delivery.as_ref().unwrap();
    assert_eq!(delivery.state, crossagents_core::RunDeliveryState::Merged);
    assert_eq!(delivery.reference.as_deref(), detail.run.landed.as_ref().map(|l| l.reference.as_str()));
    assert_eq!(delivery.verification, crossagents_core::RunVerification::Unverified);
    assert!(detail.run.pending_since.is_none());
    assert!(!detail.run.nothing_to_land);
    assert_eq!(detail.run.checks_state, Some(ChecksState::NotConfigured));
    assert!(detail.run.checks.is_empty());
    assert_eq!(
        detail
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Merged)
            .count(),
        8
    );
    assert_eq!(
        detail
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Cancelled)
            .count(),
        2
    );
    let work: crossagents_api_types::WorkDetail =
        serde_json::from_value(live.get(&format!("/v1/works/{work_id}")).await).unwrap();
    assert_eq!(work.runs[0].status, RunStatus::Completed);
    assert_eq!(work.history[0].status, RunStatus::Completed);
    assert_eq!(work.history[0].landed, detail.run.landed);
    let transcript = live
        .get(&format!("/v1/agents/{}/transcript", lead.id))
        .await;
    let ended = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "round_ended" && e["run_id"] == run.id.to_string())
        .expect("terminal event survives hub restart");
    assert_eq!(ended["status"], "completed");
}

#[tokio::test]
async fn round_handoff_uses_current_delivery_and_live_human_items() {
    use crossagents_core::{
        Agent, AgentStatus, HumanAction, HumanItem, HumanItemKind, HumanItemStatus, Run,
        RunDeliveryState, StopReason,
    };
    use std::time::Duration;

    // Use the real Hub, SQLite and Claude stream-json transport. The subprocess
    // completes each kickoff without changing the checkout or asking for work.
    let script = r#"
import json, sys
if '--version' in sys.argv:
    print('2.1.317 (Claude Code)')
    sys.exit(0)
for line in sys.stdin:
    message = json.loads(line)
    if message['type'] == 'control_request':
        print(json.dumps({'type':'control_response','response':{'subtype':'success','request_id':message['request_id'],'response':{}}}), flush=True)
    elif message['type'] == 'user':
        print(json.dumps({'type':'result','subtype':'success','is_error':False,'result':'done'}), flush=True)
"#;
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "handoff-fixture".into(),
            crossagents_plugins::PluginConfig {
                models: vec!["haiku".into()],
                native_command: vec!["python3".into(), "-u".into(), "-c".into(), script.into()],
                driver: Some(crossagents_core::DriverKind::ClaudeNative),
                ..Default::default()
            },
        );
    })
    .await;
    let repo = tempfile::tempdir().unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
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
    };
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["config", "user.name", "Test"]);
    git(repo.path(), &["config", "user.email", "test@example.com"]);
    git(repo.path(), &["commit", "--allow-empty", "-m", "start"]);
    let live = RoundHub::from_parts(t.hub, t.client);
    let _home = t._home;
    let store = live.hub.bus.store().clone();
    let agent: Agent = serde_json::from_value(
        live.send(
            "POST",
            "/v1/team-agents",
            Some(json!({
                "name": "handoff-lead", "plugin": "handoff-fixture",
                "model": "haiku", "cwd": repo.path()
            })),
            &live.token,
        )
        .await,
    )
    .unwrap();
    let first: Run = serde_json::from_value(
        live.send(
            "POST",
            "/v1/works",
            Some(json!({"request": "Start handoff fixture", "planner": agent.id})),
            &live.token,
        )
        .await,
    )
    .unwrap();

    // Join the accepted kickoff to the actual completed turn by message id.
    async fn settled_kickoff(live: &RoundHub, run: &Run) -> String {
        let store = live.hub.bus.store();
        let marker = format!("(run_id: {})", run.id);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let events = store.events_since(0, 5_000).await.unwrap();
            if let Some((message_id, text)) = events.iter().find_map(|event| match &event.kind {
                EventKind::AgentInput { id, message_id, text, .. }
                    if *id == run.planner && text.contains(&marker) => Some((*message_id, text)),
                _ => None,
            }) && events.iter().any(|event| matches!(event.kind,
                    EventKind::AgentTurnCompleted { id, message_id: completed, stop_reason: StopReason::EndTurn }
                    if id == run.planner && completed == message_id
                )) && store.get_agent(run.planner).await.unwrap().status == AgentStatus::Idle
            {
                return text.clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "kickoff for {} did not settle",
                run.id
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    settled_kickoff(&live, &first).await;
    let lead = store.get_agent(first.planner).await.unwrap();
    assert_eq!(git(&lead.cwd, &["branch", "--show-current"]), first.branch);
    let finished = live
        .send(
            "POST",
            &format!("/v1/runs/{}/finish", first.id),
            Some(json!({"summary": "First round closed"})),
            &live.token,
        )
        .await;
    assert_eq!(finished["run"]["delivery"]["state"], "no_changes");

    // A historical row predates the delivery projection. Its branch then gains
    // actual work after closing, which should be handed over as pending.
    std::fs::write(lead.cwd.join("kept.txt"), "still needed").unwrap();
    git(&lead.cwd, &["add", "kept.txt"]);
    git(&lead.cwd, &["commit", "-m", "retain work after closing"]);
    let change = git(&lead.cwd, &["rev-parse", "HEAD"]);
    let mut previous = store.get_run(first.id).await.unwrap();
    previous.delivery = None;
    store.update_run(&previous).await.unwrap();
    assert_eq!(
        live.get(&format!("/v1/runs/{}", first.id)).await["run"]["delivery"]["state"],
        "pending"
    );
    assert!(store.get_run(first.id).await.unwrap().delivery.is_none());

    // Historical approval cards may still be open in SQLite without their
    // authority receipt or live waiter. Include both a future and a past deadline.
    let now = chrono::Utc::now();
    let question = HumanItem {
        id: "handoff-question".into(),
        kind: HumanItemKind::Question,
        from: lead.id,
        run_id: Some(first.id),
        task_id: None,
        text: "ordinary question remains open".into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: now,
    };
    store.put_human_item(&question).await.unwrap();
    for (id, timeout) in [
        ("orphan-approval", now + chrono::Duration::minutes(10)),
        ("expired-approval", now - chrono::Duration::minutes(10)),
    ] {
        store
            .put_human_item(&HumanItem {
                id: id.into(),
                text: id.into(),
                timeout_at: Some(timeout),
                action: Some(HumanAction::Approval),
                ..question.clone()
            })
            .await
            .unwrap();
    }
    let session = live.hub.issue_agent_token(lead.id).await;
    let second = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({"title": "Second round", "request": "Continue the retained work"})),
            &session,
        )
        .await;
    let second = store
        .get_run(second["run_id"].as_str().unwrap().parse().unwrap())
        .await
        .unwrap();
    let kickoff = settled_kickoff(&live, &second).await;
    let handoff = kickoff.split_once("4. Open items:").unwrap().1;
    assert!(
        handoff.contains("ordinary question remains open"),
        "{kickoff}"
    );
    assert!(!handoff.contains("orphan-approval"), "{kickoff}");
    assert!(!handoff.contains("expired-approval"), "{kickoff}");
    assert!(
        handoff.contains(&format!(
            "previous round's run branch {} still holds them",
            first.branch
        )),
        "{kickoff}"
    );
    assert_eq!(second.base_branch, first.branch);
    // The expired and orphan cards are still open in the raw table, so their
    // exclusion exercises the human-item projection independent of cleanup.
    for id in ["orphan-approval", "expired-approval"] {
        assert_eq!(
            store.get_human_item(id).await.unwrap().status,
            HumanItemStatus::Open
        );
    }

    let finished = live
        .send(
            "POST",
            &format!("/v1/runs/{}/finish", second.id),
            Some(json!({"summary": "Second round closed"})),
            &live.token,
        )
        .await;
    assert_eq!(finished["run"]["delivery"]["state"], "pending");
    // The second round retained the first's work, but its actual branch now
    // has no net diff. A stale Pending snapshot must not invent a landing decision.
    git(&lead.cwd, &["revert", "--no-edit", &change]);
    assert_eq!(
        store
            .get_run(second.id)
            .await
            .unwrap()
            .delivery
            .unwrap()
            .state,
        RunDeliveryState::Pending
    );
    assert_eq!(
        live.get(&format!("/v1/runs/{}", second.id)).await["run"]["delivery"]["state"],
        "no_changes"
    );
    let session = live.hub.issue_agent_token(lead.id).await;
    let third = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({"title": "Third round", "request": "Start with no outstanding delivery"})),
            &session,
        )
        .await;
    let third = store
        .get_run(third["run_id"].as_str().unwrap().parse().unwrap())
        .await
        .unwrap();
    let kickoff = settled_kickoff(&live, &third).await;
    let handoff = kickoff.split_once("4. Open items:").unwrap().1;
    assert!(handoff.starts_with("\n- none"), "{kickoff}");
    assert!(!handoff.contains("changes not landed"), "{kickoff}");
    live.hub.shutdown();
    live.hub.wait().await.unwrap();
}
