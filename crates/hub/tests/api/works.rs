//! A work's rounds have one order: the store, not the `run.created` snapshot.
//!
//! Creating a run publishes `run.created` before the run is placed in its work, so that
//! event's `work_id` stays null. `run_next` then adds the next round to the work. The
//! transcript, including a later page and a hub that folded the log again from scratch,
//! numbers both rounds from the store. Deleting a round keeps its place, so the one after
//! it does not reuse the number.

use crossagents_core::{EventKind, LeadPlace, RunConfig, RunPolicy};
use crossagents_orchestrator::NewRun;
use crossagents_hub::{HubConfig, RunningHub};
use reqwest::Client;
use serde_json::{Value, json};

use super::TestHub;

struct Hub {
    hub: RunningHub,
    client: Client,
    token: String,
    base: String,
}

impl Hub {
    fn from_parts(hub: RunningHub, client: Client) -> Self {
        let token = hub.token.clone();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client,
            token,
            base,
        }
    }

    async fn get(&self, path: &str) -> Value {
        let resp = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{path} -> {status} {text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>, bearer: &str) -> Value {
        let url = format!("{}{path}", self.base);
        let call = match method {
            "POST" => self.client.post(url),
            "DELETE" => self.client.delete(url),
            _ => panic!("unsupported {method}"),
        };
        let call = call.bearer_auth(bearer);
        let resp = match body {
            Some(body) => call.json(&body).send().await.unwrap(),
            None => call.send().await.unwrap(),
        };
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "{method} {path} -> {status} {text}");
        if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        }
    }
}

fn round_started(body: &Value) -> Vec<(String, u64, Option<String>, u64)> {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["kind"] == "round_started")
        .map(|entry| {
            (
                entry["run_id"].as_str().unwrap().to_owned(),
                entry["round"].as_u64().unwrap(),
                entry["work_id"].as_str().map(str::to_owned),
                entry["seq"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn work_rounds_follow_the_group_not_the_creation_event() {
    let t = TestHub::start().await;
    let created = t.create_team("lead").await;
    let status = created.status();
    let body = created.text().await.unwrap();
    assert!(status.is_success(), "{body}");
    let agent: crossagents_core::Agent = serde_json::from_str(&body).unwrap();

    let live = Hub::from_parts(t.hub, t.client);
    // Kept until the restarted hub has stopped: it is the database directory.
    let _home = t._home;
    let paths = t.paths;

    // Create an initially ungrouped run through the real orchestrator and persistent store,
    // then exercise the public run_next protocol that actually assigns its work_id.
    let first = live.hub.orchestrator.create_run_with_choice(NewRun {
        request: "第一轮".into(),
        title: Some("第一轮".into()),
        team_permission: None,
        planner: agent.id,
        config: RunConfig {
            worker: agent.id,
            reviewer: None,
            auto_approve: false,
            max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
            team: vec![],
            policy: RunPolicy::default(),
        },
        repo: None,
        base_branch: None,
        lead_place: LeadPlace::InPlace,
        attachments: vec![],
    }, None, false).await.unwrap();
    assert!(first.work_id.is_some());
    let first_id = first.id.to_string();

    let store = live.hub.bus.store().clone();
    let created_work = store
        .events_since(0, 5_000)
        .await
        .unwrap()
        .into_iter()
        .find_map(|event| match event.kind {
            EventKind::RunCreated { run } if run.id.to_string() == first_id => Some(run.work_id),
            _ => None,
        });
    assert_eq!(
        created_work,
        Some(first.work_id),
        "the first event already names its work group"
    );

    live.send(
        "POST",
        &format!("/v1/runs/{first_id}/cancel"),
        Some(json!({})),
        &live.token,
    )
    .await;
    let before_group = live.get(&format!("/v1/agents/{}/transcript", agent.id)).await;
    assert_eq!(round_started(&before_group)[0].2, first.work_id.map(|id| id.to_string()));

    let session = live.hub.issue_agent_token(agent.id).await;
    let second = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({ "title": "第二轮", "request": "接着做" })),
            &session,
        )
        .await;
    let second_id = second["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("run_next did not start a round: {second}"))
        .to_owned();
    let work_id = second["work_id"].as_str().unwrap().to_owned();
    assert_eq!(live.get(&format!("/v1/runs/{first_id}")).await["run"]["work_id"], work_id);

    let transcript = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    let rounds = round_started(&transcript);
    assert_eq!(
        rounds
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
        ],
        "transcript rounds: {rounds:?}"
    );
    let ended = transcript["entries"].as_array().unwrap().iter()
        .find(|entry| entry["kind"] == "round_ended" && entry["run_id"] == first_id)
        .expect("first round ended");
    assert_eq!(ended["round"], 1);
    assert_eq!(ended["work_id"], work_id);
    let second_seq = rounds[1].3;
    let page = live
        .get(&format!(
            "/v1/agents/{}/transcript?limit=1&before={}",
            agent.id,
            second_seq + 1
        ))
        .await;
    let paged = round_started(&page);
    assert_eq!(paged.len(), 1, "page: {page}");
    assert_eq!(paged[0].0, second_id);
    assert_eq!(paged[0].1, 2, "a page must not renumber the round it holds");
    assert_eq!(paged[0].2.as_deref(), Some(work_id.as_str()));

    // Fold again from the log, as a restarted hub does. The files stay; the process does not.
    let token = live.token.clone();
    let client = live.client.clone();
    live.hub.shutdown();
    live.hub.wait().await.unwrap();
    let hub = crossagents_hub::start(HubConfig::new(paths, 0))
        .await
        .unwrap();
    let live = Hub {
        base: format!("http://{}", hub.addr),
        token,
        client,
        hub,
    };
    let again = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    assert_eq!(
        round_started(&again)
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
        ]
    );

    live.send(
        "POST",
        &format!("/v1/runs/{second_id}/cancel"),
        Some(json!({})),
        &live.token,
    )
    .await;
    live.send(
        "DELETE",
        &format!("/v1/runs/{second_id}"),
        None,
        &live.token,
    )
    .await;
    let after_delete = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    let kept = round_started(&after_delete);
    assert_eq!(kept[0].1, 1);
    assert_eq!(
        kept[1].1, 2,
        "deleting a round does not renumber the one that remains in the log"
    );

    let session = live.hub.issue_agent_token(agent.id).await;
    let third = live
        .send(
            "POST",
            "/v1/me/tools/run_next",
            Some(json!({ "title": "第三轮", "request": "再来一轮" })),
            &session,
        )
        .await;
    let third_id = third["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("run_next after delete: {third}"))
        .to_owned();
    let transcript = live
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await;
    assert_eq!(
        round_started(&transcript)
            .iter()
            .map(|(id, n, work, _)| (id.as_str(), *n, work.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (first_id.as_str(), 1, Some(work_id.as_str())),
            (second_id.as_str(), 2, Some(work_id.as_str())),
            (third_id.as_str(), 3, Some(work_id.as_str())),
        ]
    );

    assert_eq!(live.get(&format!("/v1/runs/{third_id}")).await["round"], 3);
    assert_eq!(live.get(&format!("/v1/runs/{first_id}")).await["round"], 1);

    let detail = live.get(&format!("/v1/works/{work_id}")).await;
    let places: Vec<(String, u64, bool)> = detail["rounds"]
        .as_array()
        .unwrap_or_else(|| panic!("work detail has no round order: {detail}"))
        .iter()
        .map(|place| {
            (
                place["run_id"].as_str().unwrap().to_owned(),
                place["round"].as_u64().unwrap(),
                place["deleted"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        places,
        vec![
            (first_id.clone(), 1, false),
            (second_id.clone(), 2, true),
            (third_id.clone(), 3, false),
        ]
    );
    let live_ids: Vec<&str> = detail["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["id"].as_str().unwrap())
        .collect();
    assert_eq!(live_ids, vec![first_id.as_str(), third_id.as_str()]);
}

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
    let restored = Hub::from_parts(restarted, Client::new());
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
    let live = Hub::from_parts(t.hub, t.client);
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
    let live = Hub {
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
    let live = Hub::from_parts(t.hub, t.client);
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
    async fn settled_kickoff(live: &Hub, run: &Run) -> String {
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

#[tokio::test]
async fn team_permission_is_a_persisted_work_choice() {
    use crossagents_core::{Agent, Work, WorkId};
    use reqwest::StatusCode;

    let t = TestHub::start().await;
    let lead: Agent = t.create_team("permission-lead").await.json().await.unwrap();
    let first: Agent = t.create_team("permission-first").await.json().await.unwrap();
    let second: Agent = t.create_team("permission-second").await.json().await.unwrap();
    let solo: Agent = t.create("permission-solo").await.json().await.unwrap();
    let store = t.hub.bus.store();
    store.update_agent_config(first.id, &json!({"permission":"bypass", "account":"original"})).await.unwrap();
    store.update_agent_config(second.id, &json!({"permission":"deny"})).await.unwrap();
    let now = chrono::Utc::now();
    let work = Work {
        id: WorkId::new(), title: "permissions".into(), repo: lead.home.clone(),
        lead: lead.id, team: vec![first.id, second.id], team_permission: None,
        created_at: now, updated_at: now, archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let path = format!("/v1/works/{}/team-permission", work.id);
    let put = |body: Value| t.client.put(t.url(&path)).bearer_auth(&t.hub.token).json(&body).send();
    let agent_token = t.hub.issue_agent_token(lead.id).await;
    for bearer in [&t.hub.read_token, &agent_token] {
        let response = t.client.put(t.url(&path)).bearer_auth(bearer)
            .json(&json!({"permission":"bypass"})).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(put(json!({})).await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(put(json!({"permission":"guard"})).await.unwrap().status(), StatusCode::OK);
    let work: Work = t.get(&format!("/v1/works/{}", work.id)).send().await.unwrap().json::<crossagents_api_types::WorkDetail>().await.unwrap().work;
    assert_eq!(work.team_permission, Some(crossagents_core::driver::TeamPermission::Guard));
    for member in [first.id, second.id] {
        assert_eq!(store.get_agent(member).await.unwrap().config["permission"], "guard");
    }
    assert_eq!(store.get_agent(first.id).await.unwrap().config["account"], "original");
    for independent in [lead.id, solo.id] {
        assert!(store.get_agent(independent).await.unwrap().config.get("permission").is_none());
    }
    // A selected group cannot have its shared choice changed through one agent.
    let response = t.post(&format!("/v1/agents/{}/settings", first.id))
        .json(&json!({"permission":"bypass"})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let added: Agent = t.create_team("permission-added").await.json().await.unwrap();
    let add = t.client.put(t.url(&format!("/v1/works/{}/team", work.id)))
        .bearer_auth(&t.hub.token).json(&json!({"members":[first.id, second.id, added.id]}))
        .send();
    let (added_response, permission_response) = tokio::join!(add, put(json!({"permission":"deny"})));
    added_response.unwrap().error_for_status().unwrap();
    permission_response.unwrap().error_for_status().unwrap();
    for member in [first.id, second.id, added.id] {
        assert_eq!(store.get_agent(member).await.unwrap().config["permission"], "deny");
    }
    let response = put(json!({"permission":null})).await.unwrap().error_for_status().unwrap();
    assert_eq!(response.json::<Work>().await.unwrap().team_permission, Some(crossagents_core::driver::TeamPermission::Default));
    for member in [first.id, second.id, added.id] {
        assert!(store.get_agent(member).await.unwrap().config.get("permission").is_none());
    }
    let id = work.id;
    let TestHub { hub, paths, _home, .. } = t;
    hub.shutdown();
    hub.wait().await.unwrap();
    let restarted = crossagents_hub::start(HubConfig::new(paths, 0)).await.unwrap();
    assert_eq!(restarted.bus.store().get_work(id).await.unwrap().team_permission, Some(crossagents_core::driver::TeamPermission::Default));
    assert!(restarted.bus.store().get_agent(added.id).await.unwrap().config.get("permission").is_none());
    restarted.shutdown();
    restarted.wait().await.unwrap();
}
