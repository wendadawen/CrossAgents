use std::time::Duration;

use crossagents_api_types::{Agent, ListPluginsResponse, Run};
use reqwest::StatusCode;
use serde_json::json;

use super::TestHub;

/// What `GET /v1/plugins` says is running now for `claude`, if anything.
async fn installing(t: &TestHub) -> Option<String> {
    let list: ListPluginsResponse = t
        .get("/v1/plugins")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    list.plugins
        .iter()
        .find(|p| p.name == "claude")
        .and_then(|p| p.cli.as_ref())
        .and_then(|cli| cli.installing.clone())
}

#[tokio::test]
async fn model_visibility_changes_are_persisted_and_announced_to_other_pickers() {
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "catalog-test".into(),
            crossagents_plugins::PluginConfig {
                command: vec!["node".into(), "--version".into()],
                models: vec!["alpha".into(), "beta".into()],
                ..Default::default()
            },
        );
    })
    .await;
    let mut events = t.hub.bus.subscribe();
    for (selection, expected) in [
        (
            crossagents_api_types::ModelSelection::Selected(vec!["beta".into()]),
            vec!["beta"],
        ),
        (crossagents_api_types::ModelSelection::None, Vec::new()),
        (
            crossagents_api_types::ModelSelection::All,
            vec!["alpha", "beta"],
        ),
    ] {
        let response = t
            .post("/v1/plugins/catalog-test/models")
            .json(&json!({"selection": selection}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let plugin: crossagents_api_types::PluginInfo = response.json().await.unwrap();
        assert_eq!(plugin.models, expected);
        assert_eq!(plugin.selection, selection);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(events.recv().await.unwrap().kind, crossagents_core::EventKind::PluginChanged { name } if name == "catalog-test") { break; }
            }
        }).await.expect("a mounted picker must learn about the visibility change");
        let list: ListPluginsResponse = t
            .get("/v1/plugins")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            list.plugins
                .iter()
                .find(|p| p.name == "catalog-test")
                .unwrap()
                .models,
            expected
        );
    }
}

/// / crates/hub/src/install.rs: the list says which CLI has an install or
/// upgrade in progress, so the GUI disables its button instead of meeting the 409; once the
/// job ends the field is empty again (it is kept in memory only).
#[tokio::test]
async fn plugins_report_an_install_in_progress_and_forget_it_afterwards() {
    // A description whose install command only waits: nothing is installed, and the state
    // can be read while it runs. It waits until the test lets it go (with a cap so it can
    // never hang): a fixed `sleep 2` ended before the second request on a loaded machine,
    // which then got 202 instead of the 409 this checks.
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("release");
    let slow: Vec<String> = if cfg!(windows) {
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-Command".into(),
            format!(
                "$i=0; while (!(Test-Path -LiteralPath '{}') -and $i -lt 600) {{ Start-Sleep -Milliseconds 100; $i++ }}",
                release.display()
            ),
        ]
    } else {
        vec![
            "sh".into(),
            "-c".into(),
            "i=0; while [ ! -e \"$0\" ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done".into(),
            release.display().to_string(),
        ]
    };
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "claude".into(),
            crossagents_plugins::PluginConfig {
                install: crossagents_drivers::locate::Install {
                    methods: vec![crossagents_drivers::locate::InstallMethod {
                        id: "native".into(),
                        run: slow,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    })
    .await;

    assert_eq!(installing(&t).await, None, "nothing runs at start");

    let accepted = t.post("/v1/plugins/claude/install").send().await.unwrap();
    assert_eq!(
        accepted.status(),
        StatusCode::ACCEPTED,
        "{}",
        accepted.text().await.unwrap()
    );

    // While it runs, the list says so -- and a second request is refused, as the button was
    // meant to prevent.
    assert_eq!(installing(&t).await.as_deref(), Some("install"));
    let again = t.post("/v1/plugins/claude/install").send().await.unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);

    // When it ends the field is empty again: nothing is running any more.
    std::fs::write(&release, b"").unwrap();
    for _ in 0..100 {
        if installing(&t).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(installing(&t).await, None);
}

/// What a run did stays in its workspace after the run is gone:
/// `GET /v1/history?repo=` and the work group's `history` both keep a deleted round.
#[tokio::test]
async fn run_history_outlives_the_run() {
    use std::path::PathBuf;

    use crossagents_api_types::{ListHistoryResponse, WorkDetail};
    use crossagents_core::{
        HistoryTask, RunConfig, RunHistory, RunStatus, TaskStatus, Work, WorkId,
    };

    let t = TestHub::start().await;
    let store = t.hub.bus.store().clone();
    let now = chrono::Utc::now();
    let lead: Agent = t.create_team("history-lead").await.json().await.unwrap();
    let work = Work {
        id: WorkId::new(),
        title: "登录页".into(),
        repo: PathBuf::from("/repo"),
        lead: lead.id,
        team: Vec::new(),
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let run = Run {
        origin_chat_id: None,
        work_id: Some(work.id),
        continuation: None,
        landed: None,
        lead_note: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        id: crossagents_core::RunId::new(),
        title: "登录页改版".into(),
        request: "登录页改版：布局和错误提示文案。".into(),
        planner: lead.id,
        status: RunStatus::Completed,
        config: RunConfig {
            worker: lead.id,
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: Vec::new(),
            policy: Default::default(),
        },
        repo: PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/login".into(),
        mode: crossagents_core::RunMode::worktree(),
        note: None,
        plan: Vec::new(),
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
        created_at: now,
        updated_at: now,
    };
    store.insert_run(&run).await.unwrap();
    let history = RunHistory {
        run_id: run.id,
        work_id: run.work_id,
        repo: run.repo.clone(),
        title: run.title.clone(),
        request: run.request.clone(),
        status: run.status,
        summary: Some("两个按钮加好了。".into()),
        note: None,
        base_branch: run.base_branch.clone(),
        branch: run.branch.clone(),
        landed: None,
        tasks: vec![HistoryTask {
            key: "a".into(),
            title: "布局与按钮".into(),
            assignee: Some("Rex".into()),
            model: Some("claude-haiku-4-5".into()),
            status: TaskStatus::Merged,
        }],
        merged_commits: vec!["c0ffee1".into()],
        created_at: run.created_at,
        ended_at: Some(now),
        deleted: false,
    };
    store.upsert_run_history(&history).await.unwrap();
    // One in another workspace, which must not show up in this one's history.
    store
        .upsert_run_history(&RunHistory {
            run_id: crossagents_core::RunId::new(),
            work_id: None,
            repo: PathBuf::from("/other"),
            title: "别的".into(),
            ..history.clone()
        })
        .await
        .unwrap();

    let listed: ListHistoryResponse = t
        .get("/v1/history?repo=%2Frepo")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.history.len(), 1);
    assert_eq!(listed.history[0].run_id, run.id);
    assert_eq!(
        listed.history[0].summary.as_deref(),
        Some("两个按钮加好了。")
    );
    assert_eq!(listed.history[0].tasks[0].assignee.as_deref(), Some("Rex"));
    assert!(!listed.history[0].deleted);

    // No repo: every workspace's history.
    let all: ListHistoryResponse = t
        .get("/v1/history")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(all.history.len(), 2);

    // The work group carries its rounds' history, deleted ones too.
    let detail: WorkDetail = t
        .get(&format!("/v1/works/{}", work.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail.runs.len(), 1);
    assert_eq!(detail.history.len(), 1);
    assert_eq!(detail.history[0].run_id, run.id);

    // The run goes; the record stays, marked as deleted.
    store.delete_run(run.id).await.unwrap();
    let listed: ListHistoryResponse = t
        .get("/v1/history?repo=%2Frepo")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.history.len(), 1);
    assert!(listed.history[0].deleted);
    assert_eq!(listed.history[0].tasks.len(), 1);
}

/// `GET /v1/background` lists every agent's reminders and watches by name, and
/// `DELETE /v1/background/reminders/{id}` cancels one as `remind_cancel` would.
#[tokio::test]
async fn the_background_board_lists_reminders_and_watches_and_cancels_a_reminder() {
    use crossagents_api_types::BackgroundResponse;
    use crossagents_core::{AgentId, Reminder, Watch, WatchOn, WatchTarget};

    let t = TestHub::start().await;
    let luna: Agent = t.create("Luna").await.json().await.unwrap();
    let vega: Agent = t.create("Vega").await.json().await.unwrap();
    let store = t.hub.bus.store().clone();
    let now = chrono::Utc::now();
    let later = |id: &str, minutes: i64| Reminder {
        id: id.into(),
        owner: luna.id,
        due_at: now + chrono::Duration::minutes(minutes),
        note: format!("check {id}"),
        task: None,
        only_if_open: false,
        wait_expired: false,
        created_at: now,
    };
    store.insert_reminder(&later("r-late", 90)).await.unwrap();
    store.insert_reminder(&later("r-soon", 30)).await.unwrap();
    store
        .insert_watch(&Watch {
            id: "w-1".into(),
            owner: luna.id,
            target: WatchTarget::Agent { agent_id: vega.id },
            on: vec![WatchOn::Done, WatchOn::Failed],
            created_at: now,
            expires_at: None,
            chain: 0,
            health: Default::default(),
        })
        .await
        .unwrap();
    store
        .insert_watch(&Watch {
            id: "w-gone".into(),
            owner: luna.id,
            target: WatchTarget::Agent {
                agent_id: AgentId::new(),
            },
            on: vec![WatchOn::Any],
            created_at: now,
            expires_at: None,
            chain: 0,
            health: Default::default(),
        })
        .await
        .unwrap();

    let board: BackgroundResponse = t
        .get("/v1/background")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<_> = board
        .reminders
        .iter()
        .map(|r| r.reminder.id.as_str())
        .collect();
    assert_eq!(ids, ["r-soon", "r-late"], "soonest first");
    assert!(board.reminders.iter().all(|r| r.owner_name == "Luna"));
    assert_eq!(board.watches.len(), 2);
    let w = board.watches.iter().find(|w| w.watch.id == "w-1").unwrap();
    assert_eq!(w.owner_name, "Luna");
    assert_eq!(w.target_name, "Vega");
    assert!(board.verifying.is_empty());

    // The read token may look, not cancel.
    let refused = t
        .client
        .delete(t.url("/v1/background/reminders/r-soon"))
        .bearer_auth(&t.hub.read_token)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let cancelled = t
        .delete("/v1/background/reminders/r-soon")
        .send()
        .await
        .unwrap();
    assert_eq!(cancelled.status(), StatusCode::NO_CONTENT);
    let left = store.list_reminders(Some(luna.id)).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "r-late");

    let again = t
        .delete("/v1/background/reminders/r-soon")
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn transcript_supports_progressive_pagination_slim_tools_and_gzip() {
    use crossagents_api_types::{ToolCallDetailResponse, Transcript, TranscriptItem};
    use crossagents_core::tool_lifecycle::{
        SessionInstanceId, SuccessEvidence, ToolCallKey, ToolLifecycle, ToolOutcome,
    };
    use crossagents_core::{DriverKind, EventKind, MessageId, StopReason, ToolDetail};

    let t = TestHub::start().await;
    let agent: Agent = t.create("Luna").await.json().await.unwrap();
    let store = t.hub.bus.store();

    let mut msgs = Vec::new();
    let instance = SessionInstanceId::new();
    let lifecycle = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::VendorCompleted {
                driver: DriverKind::CodexNative,
            },
        },
    };
    for i in 0..4 {
        let m = MessageId::new();
        msgs.push(m);
        let key = ToolCallKey {
            agent_id: agent.id,
            message_id: m,
            session_instance_id: instance,
            vendor_call_id: "tool-shared".into(),
        };
        store
            .append_event(EventKind::AgentInput {
                id: agent.id,
                message_id: m,
                text: format!("prompt {i}"),
                from: None,
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued: false,
                queued_reason: None,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentTurnStarted {
                id: agent.id,
                message_id: m,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentToolObserved {
                id: agent.id,
                key: key.clone(),
                started: true,
                title: Some(format!("exec {i}")),
                kind: Some("bash".into()),
                lifecycle: Some(ToolLifecycle::Running),
                output_delta: None,
                detail_snapshot: None,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentToolObserved {
                id: agent.id,
                key: key.clone(),
                started: false,
                title: None,
                kind: None,
                lifecycle: None,
                output_delta: None,
                detail_snapshot: Some(ToolDetail {
                    command: Some(format!("echo {i}")),
                    output: Some("x".repeat(400)),
                    ..ToolDetail::default()
                }),
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentToolObserved {
                id: agent.id,
                key: key.clone(),
                started: true,
                title: Some(format!("duplicate {i}")),
                kind: None,
                lifecycle: Some(ToolLifecycle::Running),
                output_delta: None,
                detail_snapshot: None,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentToolObserved {
                id: agent.id,
                key,
                started: false,
                title: None,
                kind: None,
                lifecycle: Some(lifecycle),
                output_delta: None,
                detail_snapshot: None,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentTurnCompleted {
                id: agent.id,
                message_id: m,
                stop_reason: StopReason::EndTurn,
            })
            .await
            .unwrap();
    }

    // 1. Progressive slim page: latest 2 turns, tool details stripped with `has_detail: Some(true)`.
    let page1: Transcript = t
        .get(&format!("/v1/agents/{}/transcript?limit=4&slim=true", agent.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page1.total_entries, Some(8));
    assert_eq!(page1.has_more, Some(true));
    let p1_turns: Vec<_> = page1.turns().collect();
    assert_eq!(p1_turns.len(), 2);
    assert_eq!(p1_turns[0].message_id, msgs[2]);
    assert_eq!(p1_turns[1].message_id, msgs[3]);
    assert!(p1_turns.iter().all(|turn| turn.items.len() == 1));
    match &p1_turns[1].items[0] {
        TranscriptItem::ToolCall {
            tool_call_id,
            lifecycle: actual,
            output,
            detail,
            has_detail,
            ..
        } => {
            assert_eq!(tool_call_id, "tool-shared");
            assert_eq!(*actual, lifecycle);
            assert!(output.is_none());
            assert!(detail.is_none());
            assert_eq!(*has_detail, Some(true));
        }
        other => panic!("expected slim ToolCall, got {other:?}"),
    }

    // 2. Older page via `before` seq cursor.
    let page2: Transcript = t
        .get(&format!(
            "/v1/agents/{}/transcript?limit=4&before={}&slim=true",
            agent.id, page1.entries[0].seq()
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page2.total_entries, Some(8));
    assert_eq!(page2.has_more, Some(false));
    let p2_turns: Vec<_> = page2.turns().collect();
    assert_eq!(p2_turns.len(), 2);
    assert_eq!(p2_turns[0].message_id, msgs[0]);
    assert_eq!(p2_turns[1].message_id, msgs[1]);

    // 3. Lazy details are scoped to the turn, including older paginated history.
    let instance_id = json!(instance);
    let instance_id = instance_id.as_str().unwrap();
    let selector = format!("target=key&session_instance_id={instance_id}");
    for (i, message_id) in msgs.iter().enumerate() {
        let tool_res: ToolCallDetailResponse = t
            .get(&format!(
                "/v1/agents/{}/turns/{message_id}/tools/tool-shared?{selector}",
                agent.id
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tool_res.message_id, *message_id);
        assert_eq!(tool_res.tool_call_id, "tool-shared");
        assert_eq!(tool_res.lifecycle, lifecycle);
        assert_eq!(
            tool_res.key,
            Some(ToolCallKey {
                agent_id: agent.id,
                message_id: *message_id,
                session_instance_id: instance,
                vendor_call_id: "tool-shared".into(),
            })
        );
        assert_eq!(
            tool_res.detail.as_ref().and_then(|d| d.command.as_deref()),
            Some(format!("echo {i}").as_str())
        );
    }
    let missing = t
        .get(&format!(
            "/v1/agents/{}/turns/{}/tools/tool-shared?{selector}",
            agent.id, MessageId::new()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let other: Agent = t.create("Other").await.json().await.unwrap();
    let foreign = t
        .get(&format!(
            "/v1/agents/{}/turns/{}/tools/tool-shared?{selector}",
            other.id, msgs[0]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let tool_path = format!("/v1/agents/{}/turns/{}/tools/tool-shared", agent.id, msgs[0]);
    let wrong_instance = json!(SessionInstanceId::new());
    let wrong_instance = wrong_instance.as_str().unwrap();
    for (query, status) in [
        (
            format!("target=key&session_instance_id={wrong_instance}"),
            StatusCode::NOT_FOUND,
        ),
        ("target=legacy".into(), StatusCode::NOT_FOUND),
        ("target=key".into(), StatusCode::BAD_REQUEST),
        (
            format!("target=legacy&session_instance_id={instance_id}"),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = t
            .get(&format!("{tool_path}?{query}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{query}");
    }
    let detail_path = format!("{tool_path}?{selector}");
    let other_token = t.hub.issue_agent_token(other.id).await;
    for (token, status) in [
        (&t.hub.read_token, StatusCode::OK),
        (&other_token, StatusCode::FORBIDDEN),
    ] {
        let response = t
            .client
            .get(t.url(&detail_path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }

    // 4. HTTP gzip compression works on JSON responses and skips SSE streams.
    let gz_res = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(gz_res.status(), StatusCode::OK);
    assert_eq!(
        gz_res
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    let sse_res = t
        .get("/v1/events?live=true")
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(sse_res.status(), StatusCode::OK);
    assert!(
        sse_res.headers().get("content-encoding").is_none(),
        "SSE streams must never be gzip-buffered"
    );
}


/// Round discussion is a durable hub decision. HTTP tools, policy changes and the
/// execution projection all read the same checkpoint from SQLite.
#[tokio::test]
async fn explicit_discussion_wait_is_independent_of_the_wakeup_policy() {
    use crossagents_api_types::{ExecutionActivity, RunDetail};
    use crossagents_core::{AgentClaim, ClaimRole, RunStatus};

    let t = TestHub::start().await;
    let lead: Agent = t.create_team("discussion-lead").await.json().await.unwrap();
    let mate: Agent = t.create_team("discussion-mate").await.json().await.unwrap();
    let store = t.hub.bus.store();
    let now = chrono::Utc::now();
    let work = crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: "Discussion".into(),
        repo: lead.cwd.clone(),
        lead: lead.id,
        team: vec![mate.id],
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let run: Run = serde_json::from_value(json!({
        "id": crossagents_core::RunId::new(), "work_id": work.id,
        "title": "Discussion", "request": "Keep this round open for discussion",
        "planner": lead.id, "status": "planning",
        "config": { "worker": mate.id, "max_attempts": 3, "team": [mate.id],
            "policy": { "continuation": { "max_attempts": 3, "interval_seconds": 3600 } } },
        "repo": lead.cwd, "base_branch": "", "branch": "",
        "mode": crossagents_core::RunMode::in_place(crossagents_core::WorkspaceVcs::None),
        "created_at": now, "updated_at": now
    })).unwrap();
    store.insert_run(&run).await.unwrap();
    store.claim_agent(&AgentClaim::new(lead.id, run.id, None, ClaimRole::Lead, false)).await.unwrap();
    let lead_token = t.hub.issue_agent_token(lead.id).await;
    let mate_token = t.hub.issue_agent_token(mate.id).await;
    let wait_url = t.url("/v1/me/tools/run_wait");
    let wait = json!({ "reason": "Keep this round open for discussion" });
    assert!(!t.client.post(&wait_url).bearer_auth(&mate_token).json(&wait)
        .send().await.unwrap().status().is_success());
    t.client.post(&wait_url).bearer_auth(&lead_token).json(&wait)
        .send().await.unwrap().error_for_status().unwrap();

    let path = format!("/v1/runs/{}", run.id);
    for update in [
        json!({ "continuation": { "enabled": false } }),
        json!({ "continuation": { "enabled": true, "interval_seconds": 3600 }, "reset_attempts": true }),
    ] {
        let detail: RunDetail = t.post(&format!("{path}/policy")).json(&update)
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(detail.activity, Some(ExecutionActivity::WaitingHuman));
        assert_eq!(detail.run.status, RunStatus::Planning);
        let state = detail.run.continuation.unwrap();
        assert_eq!(state.phase, "waiting_user");
        assert_eq!(state.next_step, "Keep this round open for discussion");
        assert!(state.next_at.is_none());
    }
    t.hub.orchestrator.continue_runs().await;
    let parked: RunDetail = t.get(&path).send().await.unwrap().json().await.unwrap();
    assert_eq!(parked.activity, Some(ExecutionActivity::WaitingHuman));
    assert!(parked.run.is_waiting_for_user());

    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    let hub = crossagents_hub::start(crossagents_hub::HubConfig::new(t.paths, 0)).await.unwrap();
    let base = format!("http://{}", hub.addr);
    let client = t.client;
    hub.orchestrator.continue_runs().await;
    let restored: RunDetail = client.get(format!("{base}{path}")).bearer_auth(&hub.token)
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(restored.run.continuation, parked.run.continuation);
    assert_eq!(restored.activity, Some(ExecutionActivity::WaitingHuman));

    let lead_token = hub.issue_agent_token(lead.id).await;
    client.post(format!("{base}/v1/me/tools/run_resume")).bearer_auth(&lead_token).json(&json!({}))
        .send().await.unwrap().error_for_status().unwrap();
    let resumed: RunDetail = client.get(format!("{base}{path}")).bearer_auth(&hub.token)
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(resumed.run.status, RunStatus::Planning);
    assert!(!resumed.run.is_waiting_for_user());
    assert_eq!(resumed.activity, Some(ExecutionActivity::Retrying));
    hub.shutdown();
    hub.wait().await.unwrap();
}

#[tokio::test]
async fn run_trace_keeps_persisted_command_evidence_in_its_own_domain() {
    use crossagents_api_types::{CommandTraceEvidence, RunTrace, ToolCallDetailResponse};
    use crossagents_core::exec::{
        ExecutionOutcome, ExecutionPhase, ExecutionReceipt, NotStartedReason,
    };
    use crossagents_core::tool_lifecycle::{
        SessionInstanceId, SuccessEvidence, ToolCallKey, ToolLifecycle, ToolOutcome, UnknownEvidence,
    };
    use crossagents_core::{DriverKind, EventKind, MessageId, TaskId, TaskStatus, ToolStatus};

    let t = TestHub::start().await;
    let lead: Agent = t.create_team("trace-lead").await.json().await.unwrap();
    let worker: Agent = t.create_team("trace-worker").await.json().await.unwrap();
    let store = t.hub.bus.store();
    let now = chrono::Utc::now();
    let run: Run = serde_json::from_value(json!({
        "id": crossagents_core::RunId::new(),
        "title": "Command evidence", "request": "Read the trace",
        "planner": lead.id, "status": "completed",
        "config": { "worker": worker.id, "max_attempts": 3, "team": [worker.id] },
        "repo": lead.cwd, "base_branch": "", "branch": "",
        "mode": crossagents_core::RunMode::in_place(crossagents_core::WorkspaceVcs::None),
        "created_at": now, "updated_at": now
    }))
    .unwrap();
    store.insert_run(&run).await.unwrap();
    let task = TaskId::new();
    let message = MessageId::new();
    let key = ToolCallKey {
        agent_id: worker.id,
        session_instance_id: SessionInstanceId::new(),
        message_id: message,
        vendor_call_id: "call".into(),
    };
    let lifecycle = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::VendorExitZero {
                driver: DriverKind::CodexNative,
            },
        },
    };
    let receipt = ExecutionReceipt::new(ExecutionOutcome::not_started(
        ExecutionPhase::Acquire,
        NotStartedReason::LockTimeout,
    ));
    let old: EventKind = serde_json::from_value(json!({
        "type": "task.command", "data": {
            "run_id": run.id, "id": task, "key": "test", "by": lead.id,
            "command": "legacy checker", "exit_code": 0, "duration_ms": 2
        }
    }))
    .unwrap();

    for event in [
        EventKind::TaskStatusChanged {
            run_id: run.id,
            id: task,
            key: "test".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(worker.id),
        },
        EventKind::AgentTurnStarted {
            id: worker.id,
            message_id: message,
        },
        EventKind::AgentToolObserved {
            id: worker.id,
            key: key.clone(),
            started: true,
            title: Some("echo vendor".into()),
            kind: Some("execute".into()),
            lifecycle: Some(lifecycle),
            output_delta: Some("vendor output".into()),
            detail_snapshot: None,
        },
        EventKind::AgentToolCall {
            id: worker.id,
            tool_call_id: "legacy".into(),
            title: "legacy vendor".into(),
            kind: Some("execute".into()),
            status: ToolStatus::Completed,
        },
        EventKind::TaskCommand {
            run_id: run.id,
            id: task,
            key: "test".into(),
            by: lead.id,
            command: "actual checker".into(),
            execution_id: Some(receipt.id),
            outcome: receipt.outcome,
            duration_ms: 1,
        },
        old,
    ] {
        store.append_event(event).await.unwrap();
    }

    let legacy: ToolCallDetailResponse = t
        .get(&format!(
            "/v1/agents/{}/turns/{message}/tools/legacy?target=legacy",
            worker.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(legacy.message_id, message);
    assert_eq!(legacy.tool_call_id, "legacy");
    assert_eq!(legacy.key, None);
    assert_eq!(
        legacy.lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::LegacyMissingEvidence,
            },
        }
    );

    let trace: RunTrace = t
        .get(&format!("/v1/runs/{}/trace", run.id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let lane = &trace.tasks[0].lane;
    assert_eq!(lane.commands.len(), 4);
    assert_eq!(
        lane.commands[0].evidence,
        CommandTraceEvidence::VendorTool { key, lifecycle }
    );
    assert_eq!(
        lane.commands[0].output_tail.as_deref(),
        Some("vendor output")
    );
    assert_eq!(
        lane.commands[1].evidence,
        CommandTraceEvidence::Unknown { checker: false }
    );
    assert_eq!(
        lane.commands[2].evidence,
        CommandTraceEvidence::LocalExecutor {
            execution_id: receipt.id,
            outcome: receipt.outcome,
        }
    );
    assert_eq!(
        lane.commands[3].evidence,
        CommandTraceEvidence::Unknown { checker: true }
    );
    assert!(lane.mcp_requests.is_empty());
}
