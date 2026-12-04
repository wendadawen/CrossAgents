use std::time::Duration;

use crossagents_api_types::{Agent, ListAgentsResponse};
use crossagents_hub::HubConfig;
use futures::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::TestHub;

#[tokio::test]
async fn a_started_hub_does_not_install_tool_shims() {
    let t = TestHub::start().await;
    assert!(!t.paths.home.join("shims").exists());
}

#[tokio::test]
async fn health_is_public_and_everything_else_needs_the_token() {
    let t = TestHub::start().await;
    let health: Value = t
        .client
        .get(t.url("/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["status"], "ok");

    let anon = t.client.get(t.url("/v1/agents")).send().await.unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    let body: Value = anon.json().await.unwrap();
    assert_eq!(body["error"]["code"], "unauthorized");

    let wrong = t
        .client
        .get(t.url("/v1/agents"))
        .bearer_auth("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    assert_eq!(
        t.get("/v1/info").send().await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn create_agent_cursor_permission() {
    let t = TestHub::start().await;
    let cwd = t._home.path().display().to_string();
    for (name, plugin, permission) in [
        ("cursor-guard", "cursor", "guard"),
        ("cursor-bypass", "cursor", "bypass"),
        ("claude-guard", "claude", "guard"),
    ] {
        let response = t
            .post("/v1/agents")
            .json(&json!({
                "name": name, "plugin": plugin, "cwd": cwd,
                "config": { "permission": permission }
            }))
            .send()
            .await
            .unwrap();
        if cfg!(windows) && plugin == "cursor" && permission == "guard" {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body: Value = response.json().await.unwrap();
            assert_eq!(
                body["error"]["message"],
                "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)"
            );
        } else {
            assert_eq!(response.status(), StatusCode::CREATED);
            let agent: Agent = response.json().await.unwrap();
            assert_eq!(agent.config["permission"], permission);
        }
    }
    let agents: ListAgentsResponse = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agents.agents.len(), if cfg!(windows) { 2 } else { 3 });
}

#[tokio::test]
async fn cursor_mcp_roster_uses_driver_permission_and_persisted_protocol() {
    use crossagents_core::{DriverKind, EventKind, NEW_SESSION, RESUME_SESSION};

    // A real hub, with the Cursor driver registered under a different plugin name.
    // No authenticated vendor CLI is needed to exercise the persisted state and API.
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "cursor-fixture".into(),
            crossagents_plugins::PluginConfig {
                driver: Some(DriverKind::CursorNative),
                native_command: vec!["missing-cursor-fixture".into()],
                ..Default::default()
            },
        );
    })
    .await;
    let store = t.hub.bus.store();
    let cases = [
        (
            "explicit-new",
            json!({"permission":"bypass"}),
            None,
            "acp_eligible",
        ),
        ("default-new", json!({}), None, "explicit_bypass_required"),
        ("deny-new", json!({"permission":"deny"}), None, "controlled"),
        (
            "guard-new",
            json!({"permission":"guard"}),
            None,
            "controlled",
        ),
        (
            "old-headless",
            json!({"permission":"bypass"}),
            Some("old-chat"),
            "headless_history",
        ),
        (
            "acp-resume",
            json!({"permission":"bypass"}),
            Some("cursor-acp:ready"),
            "acp_eligible",
        ),
        (
            "acp-deny",
            json!({"permission":"deny"}),
            Some("cursor-acp:ready"),
            "acp_resume_restricted",
        ),
        (
            "acp-default",
            json!({}),
            Some("cursor-acp:ready"),
            "acp_resume_restricted",
        ),
        (
            "pinned-old",
            json!({"permission":"bypass", (RESUME_SESSION):"old-chat"}),
            Some("cursor-acp:ready"),
            "headless_history",
        ),
        (
            "renewed",
            json!({"permission":"bypass", (NEW_SESSION):true}),
            Some("old-chat"),
            "acp_eligible",
        ),
        (
            "invalid-id",
            json!({"permission":"bypass"}),
            Some("cursor-acp:"),
            "invalid_acp_id",
        ),
    ];
    let mut members = Vec::new();
    for (name, config, previous, expected) in cases {
        let agent: Agent = t.post("/v1/team-agents")
            .json(&json!({"name":name,"plugin":"cursor-fixture","cwd":t._home.path(),"config":config}))
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        if let Some(session_id) = previous {
            store
                .append_event(EventKind::AgentSessionStarted {
                    id: agent.id,
                    session_id: session_id.into(),
                })
                .await
                .unwrap();
        }
        let roster: Value = t
            .get("/v1/agents")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let entry = roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == agent.id.to_string())
            .unwrap();
        assert_eq!(entry["cursor_mcp"], expected, "{name}: {entry}");
        assert_eq!(entry["config"], config, "permission was mutated for {name}");
        members.push(agent);
    }
    // A prospective guarded run changes only the inherited effective policy, never the
    // stored override.
    let lead: Agent = t.create_team("roster-lead").await.json().await.unwrap();
    let mut run = t
        .hub
        .orchestrator
        .create_run_with_choice(
            crossagents_orchestrator::NewRun {
                team_permission: None,
                planner: lead.id,
                title: Some("Cursor roster".into()),
                request: "fixture run".into(),
                config: crossagents_core::RunConfig {
                    worker: members[0].id,
                    reviewer: None,
                    auto_approve: false,
                    max_attempts: 1,
                    team: members[..5].iter().map(|a| a.id).collect(),
                    policy: crossagents_core::RunPolicy::default(),
                },
                repo: None,
                base_branch: None,
                lead_place: crossagents_core::LeadPlace::InPlace,
                attachments: vec![],
            },
            None,
            false,
        )
        .await
        .unwrap();
    for (approval, default_status) in [
        (crossagents_core::ApprovalPolicy::Guard, "controlled"),
        (
            crossagents_core::ApprovalPolicy::Off,
            "explicit_bypass_required",
        ),
    ] {
        run.config.policy.approvals = approval;
        store.update_run(&run).await.unwrap();
        let roster: Value = t
            .get(&format!("/v1/agents?run={}", run.id))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let entry = |name: &str| {
            roster["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == name)
                .unwrap()
        };
        assert_eq!(entry("default-new")["cursor_mcp"], default_status);
        assert_eq!(entry("default-new")["config"], json!({}));
        assert_eq!(entry("explicit-new")["cursor_mcp"], "acp_eligible");
        assert_eq!(entry("old-headless")["cursor_mcp"], "headless_history");
    }
    let solo: Agent = t.create("non-cursor").await.json().await.unwrap();
    let roster: Value = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry = roster["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == solo.id.to_string())
        .unwrap();
    assert!(entry.get("cursor_mcp").is_none());
}

/// Cross the real Hub, runtime and driver boundary with a deterministic CLI subprocess.
#[tokio::test]
async fn cursor_mcp_mode_matches_real_hub_mock_launch_and_resume() {
    use crossagents_core::{DriverKind, McpServerSpec, Work, WorkId};

    let log = tempfile::tempdir().unwrap();
    let cli_log = log.path().join("cli.jsonl");
    let script = r#"
import json, sys
log = sys.argv[1]
def record(value):
    with open(log, 'a', encoding='utf-8') as f:
        f.write(json.dumps(value) + '\n')
def send(value):
    print(json.dumps(value), flush=True)
mode = sys.argv[2]
if mode == '--version':
    print('2026.12.1')
elif mode == 'create-chat':
    record({'method':'create-chat'})
    print('headless-chat', flush=True)
elif mode == 'acp':
    for line in sys.stdin:
        req = json.loads(line)
        method = req.get('method')
        if method == 'initialize':
            result = {'protocolVersion':1,'agentCapabilities':{'loadSession':True}}
        elif method in ['session/new','session/load']:
            record({'method':method,'servers':[s['name'] for s in req['params']['mcpServers']]})
            result = {'sessionId': 'acp-chat'}
        elif method == 'session/prompt':
            send({'jsonrpc':'2.0','id':100,'method':'session/request_permission','params':{'sessionId':'acp-chat','toolCall':{'toolCallId':'fixture-tool','title':'probe: ping','kind':'other'},'options':[{'optionId':'allow-once','kind':'allow_once'},{'optionId':'reject-once','kind':'reject_once'}]}})
            reply = json.loads(sys.stdin.readline())
            record({'method':'permission','outcome':reply['result']['outcome']})
            result = {'stopReason':'end_turn'}
        else:
            continue
        send({'jsonrpc':'2.0','id':req['id'],'result':result})
else:
    print(json.dumps({'type':'result','subtype':'success','result':'done','is_error':False}), flush=True)
"#;
    let t = TestHub::start_with(|config| {
        config.plugins.insert(
            "cursor-fixture".into(),
            crossagents_plugins::PluginConfig {
                driver: Some(DriverKind::CursorNative),
                native_command: vec![
                    "python3".into(),
                    "-u".into(),
                    "-c".into(),
                    script.into(),
                    cli_log.display().to_string(),
                ],
                ..Default::default()
            },
        );
        config.mcp_command = Some(vec!["fixture-collab".into()]);
        config.mcp_servers.push(McpServerSpec {
            name: "extra".into(),
            command: "fixture-extra".into(),
            args: vec![],
            env: Default::default(),
        });
    })
    .await;
    let create = |name: &str, config: Value, team: bool| {
        let req = t.post(if team { "/v1/team-agents" } else { "/v1/agents" })
            .json(&json!({"name":name,"plugin":"cursor-fixture","cwd":t._home.path(),"config":config}));
        async move {
            req.send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Agent>()
                .await
                .unwrap()
        }
    };
    let acp = create("acp-team", json!({"permission":"bypass"}), true).await;
    let default = create("default-team", json!({}), true).await;
    let solo = create("acp-solo", json!({"permission":"bypass"}), false).await;
    let mut controlled = Vec::new();
    if !cfg!(windows) {
        controlled.push(create("guard-team", json!({"permission":"guard"}), true).await);
        controlled.push(create("deny-team", json!({"permission":"deny"}), true).await);
    }
    let store = t.hub.bus.store();
    let now = chrono::Utc::now();
    let work_id = WorkId::new();
    store
        .insert_work(&Work {
            id: work_id,
            title: "Cursor fixture".into(),
            repo: acp.cwd.clone(),
            lead: acp.id,
            team: std::iter::once(default.id)
                .chain(controlled.iter().map(|a| a.id))
                .collect(),
            team_permission: None,
            created_at: now,
            updated_at: now,
            archived_at: None,
        })
        .await
        .unwrap();

    let start = |agent: &Agent| t.post(&format!("/v1/agents/{}/start", agent.id)).send();
    let stop = |agent: &Agent| t.post(&format!("/v1/agents/{}/stop", agent.id)).send();
    for (agent, expected) in [
        (&acp, "cursor-acp:acp-chat"),
        (&default, "headless-chat"),
        (&solo, "cursor-acp:acp-chat"),
    ]
    .into_iter()
    .chain(controlled.iter().map(|agent| (agent, "headless-chat")))
    {
        start(agent).await.unwrap().error_for_status().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if store.last_session_id(agent.id).await.unwrap().as_deref() == Some(expected) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    // Resume explicitly opted-in ACP and preserve a historical headless ID even after
    // explicit bypass is chosen. A settings change may stop the idle session itself.
    stop(&acp).await.unwrap().error_for_status().unwrap();
    start(&acp).await.unwrap().error_for_status().unwrap();
    stop(&default).await.unwrap().error_for_status().unwrap();
    t.client.put(t.url(&format!("/v1/works/{work_id}/team-permission")))
        .bearer_auth(&t.hub.token)
        .json(&json!({"permission":"bypass"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    start(&default).await.unwrap().error_for_status().unwrap();
    t.post(&format!("/v1/agents/{}/messages", acp.id))
        .json(&json!({"text":"Call the fixture probe."}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::fs::read_to_string(&cli_log)
                .unwrap()
                .contains("allow-once")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let roster: Value = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry = |name: &str| {
        roster["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()
    };
    assert_eq!(entry("acp-team")["cursor_mcp"], "acp_eligible");
    assert_eq!(entry("default-team")["cursor_mcp"], "headless_history");
    assert_eq!(entry("default-team")["config"]["permission"], "bypass");
    assert!(entry("acp-solo")["team_work_id"].is_null());

    let lines: Vec<Value> = std::fs::read_to_string(&cli_log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let mut expected = vec![
        json!({"method":"session/new","servers":["crossagents","extra"]}),
        json!({"method":"create-chat"}),
        json!({"method":"session/new","servers":["crossagents","extra"]}),
    ];
    expected.extend(controlled.iter().map(|_| json!({"method":"create-chat"})));
    expected.extend([
        json!({"method":"session/load","servers":["crossagents","extra"]}),
        json!({"method":"permission","outcome":{"outcome":"selected","optionId":"allow-once"}}),
    ]);
    assert_eq!(lines, expected);
    for agent in [&acp, &default, &solo].into_iter().chain(controlled.iter()) {
        stop(agent).await.unwrap().error_for_status().unwrap();
    }
}

#[tokio::test]
async fn agent_lifecycle() {
    let t = TestHub::start().await;
    let created = t.create("alice").await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let alice: Agent = created.json().await.unwrap();
    assert_eq!(alice.name, "alice");

    // A name a person typed is theirs: taken (ignoring case) is a conflict, not "alice 2".
    assert_eq!(t.create("alice").await.status(), StatusCode::CONFLICT);
    assert_eq!(t.create("Alice").await.status(), StatusCode::CONFLICT);
    assert_eq!(t.create("Bad/Name").await.status(), StatusCode::BAD_REQUEST);

    let list: ListAgentsResponse = t
        .get("/v1/agents")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.agents.len(), 1);
    assert_eq!(list.agents[0].agent, alice);
    assert_eq!(list.agents[0].session_domain, crossagents_core::SessionDomain::Solo);
    assert_eq!(list.agents[0].team_work_id, None);
    assert_eq!(list.agents[0].last_activity_at, None);
    assert_eq!(list.agents[0].now, None);

    let by_name = t.get("/v1/agents/alice").send().await.unwrap();
    assert_eq!(by_name.status(), StatusCode::NOT_FOUND);
    let by_id: Agent = t
        .get(&format!("/v1/agents/{}", alice.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_id, alice);

    let deleted = t.delete(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let missing = t.get(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn roster_http_matches_persisted_identity_permission_and_activity() {
    use crossagents_core::{AgentClaim, ClaimRole, EventKind, NowKind, OutputStream, Run, RunConfig, RunId, RunMode, RunStatus, SessionDomain, Task, TaskId, TaskStatus, Work, WorkId, driver::TeamPermission};

    let t = TestHub::start().await;
    let solo: Agent = t.create("z-solo").await.json().await.unwrap();
    let lead: Agent = t.create_team("a-lead").await.json().await.unwrap();
    let worker: Agent = t.create_team("m-worker").await.json().await.unwrap();
    let staged: Agent = t.create_team("b-staged").await.json().await.unwrap();
    let store = t.hub.bus.store();
    let timestamp = chrono::Utc::now();
    let mut work = Work {
        id: WorkId::new(), title: "Roster".into(), repo: lead.home.clone(),
        lead: lead.id, team: vec![worker.id], team_permission: Some(TeamPermission::Deny),
        created_at: timestamp, updated_at: timestamp, archived_at: None,
    };
    store.insert_work(&work).await.unwrap();
    let run = Run {
        id: RunId::new(), work_id: Some(work.id), title: "Roster round".into(),
        request: "fixture".into(), planner: lead.id, status: RunStatus::Running,
        config: RunConfig { worker: worker.id, reviewer: None, auto_approve: false, max_attempts: 3, team: vec![worker.id], policy: Default::default() },
        repo: work.repo.clone(), base_branch: String::new(), branch: String::new(),
        mode: RunMode::in_place(crossagents_core::WorkspaceVcs::None),
        origin_chat_id: None, continuation: None, landed: None, lead_note: None,
        summary: None, checks: vec![], checks_state: None, note: None, plan: vec![],
        checks_snapshot: None, checks_commit: None, nothing_to_land: false,
        checks_expected: None, delivery: None, pending_since: None,
        created_at: timestamp, updated_at: timestamp,
    };
    store.insert_run(&run).await.unwrap();
    let task = Task {
        id: TaskId::new(),
        run_id: run.id,
        key: "roster".into(),
        title: "Roster task".into(),
        spec: Default::default(),
        depends_on: vec![],
        issuer: Some(lead.id),
        assignee: Some(worker.id),
        reviewer: None,
        worker_template: Some(worker.id),
        reviewer_template: None,
        worker_fresh: false,
        worker_restore: false,
        reviewer_fresh: true,
        worker_session: None,
        reviewer_session: None,
        model: None,
        effort: None,
        status: TaskStatus::Running,
        attempts: 1,
        runs: vec![],
        nudges: 0,
        branch: None,
        worktree: None,
        report: Default::default(),
        parent: None,
        progress: None,
        handoffs: vec![],
        created_at: timestamp,
        updated_at: timestamp,
    };
    store.insert_task(&task).await.unwrap();
    let claim = AgentClaim::new(worker.id, run.id, Some(task.id), ClaimRole::Worker, false);
    assert_eq!(store.claim_agent(&claim).await.unwrap(), None);
    work.team.clear();
    store.update_work(&work).await.unwrap();
    let activity = store.append_event(EventKind::AgentOutput {
        id: worker.id, stream: OutputStream::Text, text: "activity".into(),
    }).await.unwrap();
    store.update_agent_topic(worker.id, Some("metadata")).await.unwrap();

    let wire: Value = t.get("/v1/agents").send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let response: ListAgentsResponse = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&response).unwrap(), wire);
    let persisted = store.roster_snapshot().await.unwrap();
    assert_eq!(persisted.len(), 4);
    assert_eq!(response.agents.len(), persisted.len());
    for (entry, snapshot) in response.agents.iter().zip(persisted) {
        assert_eq!(entry.agent, snapshot.agent);
        assert_eq!(entry.last_activity_at, snapshot.last_activity_at);
        let id = entry.agent.id;
        let expected_domain = if id == solo.id { SessionDomain::Solo } else { SessionDomain::Team };
        let expected_owner = if id == worker.id || id == lead.id { Some(work.id) } else { None };
        assert_eq!(entry.session_domain, expected_domain);
        assert_eq!(entry.team_work_id, expected_owner);
    }
    let worker_entry = response.agents.iter().find(|entry| entry.agent.id == worker.id).unwrap();
    assert_eq!(worker_entry.agent.config["permission"], "deny");
    assert_eq!(worker_entry.last_activity_at, Some(activity.ts));
    let now = worker_entry.now.as_ref().unwrap();
    assert_eq!((now.kind, now.run_id), (NowKind::Working, run.id));
    assert_eq!(now.run_title, run.title);
    assert_eq!(now.task_key.as_deref(), Some(task.key.as_str()));
    let staged_entry = response.agents.iter().find(|entry| entry.agent.id == staged.id).unwrap();
    assert_eq!(staged_entry.team_work_id, None);
    assert_eq!(staged_entry.last_activity_at, None);
    assert_eq!(staged_entry.now, None);
    assert_eq!(staged_entry.delivery.queued, 0);

    assert!(store.release_agent(worker.id, run.id).await.unwrap());
    let response: ListAgentsResponse = t.get("/v1/agents").send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let worker_entry = response.agents.iter().find(|entry| entry.agent.id == worker.id).unwrap();
    assert_eq!(worker_entry.team_work_id, Some(work.id));
    assert_eq!(worker_entry.now, None);
    assert_eq!(worker_entry.last_activity_at, Some(activity.ts));
}

#[tokio::test]
async fn names_are_for_people() {
    let t = TestHub::start().await;
    assert_eq!(t.create("alice").await.status(), StatusCode::CREATED);
    // Names are for people: spaces and any script are fine; the address is the id.
    assert_eq!(t.create("Nova 2").await.status(), StatusCode::CREATED);
    // No name: the hub makes one up, and says so.
    let made: Value = t
        .post("/v1/agents")
        .json(&json!({ "plugin": "claude", "cwd": "" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(made["name_source"], "generated", "{made}");
    assert!(
        !crossagents_core::names::is_vendor_word(made["name"].as_str().unwrap(), &[]),
        "{made}"
    );
}

#[tokio::test]
async fn bad_cwd_is_rejected() {
    let t = TestHub::start().await;
    let resp = t
        .post("/v1/agents")
        .json(&json!({ "name": "a", "plugin": "claude", "cwd": "/definitely/not/here" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_agent_without_cwd_gets_a_chat_directory() {
    let t = TestHub::start().await;
    let resp = t
        .post("/v1/agents")
        .json(&json!({ "name": "Kai", "topic": "写个冒泡排序", "plugin": "claude", "cwd": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let agent: Value = resp.json().await.unwrap();
    let cwd = std::path::PathBuf::from(agent["cwd"].as_str().unwrap());
    assert!(cwd.is_dir());
    // By id: the name can change.
    let id = agent["id"].as_str().unwrap();
    assert!(cwd.ends_with(format!("chats/{id}")), "{}", cwd.display());
    assert_eq!(agent["topic"], "写个冒泡排序");
}

/// The commands an agent's CLI brings are unknown until a session reports them.
#[tokio::test]
async fn commands_are_unknown_until_a_session_reports_them() {
    let t = TestHub::start().await;
    let quiet: Agent = t.create("quiet").await.json().await.unwrap();

    let body: Value = t
        .get(&format!("/v1/agents/{}/commands", quiet.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["known"], false);
    assert_eq!(body["commands"], json!([]));
    assert!(
        body["note"].as_str().unwrap().contains("还没启动过会话"),
        "{body}"
    );

    assert_eq!(
        t.get("/v1/agents/nobody/commands")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn model_and_effort_are_set_together_and_effort_can_be_cleared() {
    let t = TestHub::start().await;
    let a: Agent = t.create("a").await.json().await.unwrap();
    let set = |body: Value| {
        t.post(&format!("/v1/agents/{}/model", a.id))
            .json(&body)
            .send()
    };

    let agent: Value = set(json!({ "model": "opus", "effort": "high" }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agent["model"], "opus");
    assert_eq!(agent["config"]["effort"], "high");

    // No effort: the model changes, the effort stays.
    let agent: Value = set(json!({ "model": "sonnet" }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agent["model"], "sonnet");
    assert_eq!(agent["config"]["effort"], "high");

    // Empty effort: back to the model's default, also after a reload.
    set(json!({ "model": "sonnet", "effort": "" }))
        .await
        .unwrap();
    let agent: Value = t
        .get(&format!("/v1/agents/{}", a.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        agent["config"].get("effort").is_none(),
        "{}",
        agent["config"]
    );
}

/// Reads SSE `data:` payloads until `n` events have arrived.
async fn read_events(resp: reqwest::Response, n: usize) -> Vec<Value> {
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let mut events = Vec::new();
    while events.len() < n {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("timed out waiting for events")
            .expect("stream ended")
            .unwrap();
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data: ").or(line.strip_prefix("data:")) {
                    events.push(serde_json::from_str(data).unwrap());
                }
            }
        }
    }
    events
}

#[tokio::test]
async fn events_replay_history_then_follow_live() {
    let t = TestHub::start().await;
    let alice: Agent = t.create("alice").await.json().await.unwrap();

    let resp = t.get("/v1/events?since=0").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // Deleting stops the session first, which says what it now does with messages
    //, then removes it.
    let reader = tokio::spawn(read_events(resp, 4));

    // Give the stream time to replay history before producing a live event.
    tokio::time::sleep(Duration::from_millis(100)).await;
    t.delete(&format!("/v1/agents/{}", alice.id)).send().await.unwrap();

    let events = reader.await.unwrap();
    let types: Vec<_> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "hub.started",
            "agent.created",
            "agent.delivery_changed",
            "agent.removed"
        ]
    );
    let seqs: Vec<_> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));

    // Resuming after the first event skips it.
    let resumed = t
        .get("/v1/events")
        .header("Last-Event-ID", seqs[0].to_string())
        .send()
        .await
        .unwrap();
    let again = read_events(resumed, 2).await;
    assert_eq!(again[0]["seq"].as_u64().unwrap(), seqs[1]);
}

#[tokio::test]
async fn second_hub_on_same_home_fails() {
    let t = TestHub::start().await;
    let second = crossagents_hub::start(HubConfig::new(t.paths.clone(), 0)).await;
    let err = second.err().expect("second hub must not start");
    assert!(err.to_string().contains("already running"), "{err}");
}

#[tokio::test]
async fn shutdown_over_api_stops_hub_and_removes_hub_file() {
    let t = TestHub::start().await;
    assert!(t.paths.hub_file().exists());
    // An open event stream must not block shutdown.
    let _stream = t.get("/v1/events").send().await.unwrap();

    let resp = t.post("/v1/shutdown").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    tokio::time::timeout(Duration::from_secs(5), t.hub.wait())
        .await
        .expect("hub did not stop")
        .unwrap();
    assert!(!t.paths.hub_file().exists());
}

#[tokio::test]
async fn solo_chat_cannot_enter_team_protocol() {
    let t = TestHub::start().await;
    let response = t.create("solo-boundary").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let agent: Agent = response.json().await.unwrap();
    let request = json!({"planner": agent.id, "request": "team boundary", "auto_approve": false});
    let response = t.post("/v1/runs").json(&request).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let response = t.post("/v1/works").json(&request).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let token = t.hub.issue_agent_token(agent.id).await;
    let response = t.client.get(t.url("/v1/me/tools"))
        .bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let tools: Value = response.json().await.unwrap();
    let names = tools["tools"].as_array().unwrap().iter()
        .map(|tool| tool["name"].as_str().unwrap()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names, std::collections::BTreeSet::from([
        "browser_open", "browser_snapshot", "browser_click", "browser_type", "browser_select",
        "browser_press", "browser_scroll", "browser_wait", "browser_navigate", "browser_screenshot",
        "browser_console", "browser_tabs", "browser_close",
    ]));
    for tool in [
        "whoami", "agent_list", "agent_get", "agent_send", "message_withdraw", "session_search",
        "session_read", "remind_set", "remind_list", "remind_cancel", "watch", "human_ask", "human_notify",
        "note_write", "note_read", "note_list", "usage_get", "watch_list", "watch_cancel", "run_next",
        "plan_submit", "task_create", "task_list", "task_get", "task_update", "task_assign", "task_cancel",
        "task_answer", "workspace_diff", "workspace_read", "workspace_run", "gui_screenshot", "checks_run",
        "review_request", "task_accept", "task_verify", "task_rework", "handoff_preview", "task_drop",
        "branch_sync", "agent_spawn", "agent_retire", "agent_set_model", "agent_interrupt", "run_land",
        "run_finish", "run_apply", "task_progress", "task_complete", "task_fail", "task_ask", "review_submit",
    ] {
        let response = t.client.post(t.url(&format!("/v1/me/tools/{tool}")))
            .bearer_auth(&token).json(&json!({})).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{tool}");
        let body: Value = response.json().await.unwrap();
        assert!(body["error"]["message"].as_str().unwrap().contains("not available"), "{tool}: {body}");
    }
    let response = t.client.get(t.url("/v1/agents"))
        .bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = t.client.get(t.url("/v1/me"))
        .bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}


#[tokio::test]
async fn explicit_team_work_rejects_solo_and_foreign_members() {
    let t = TestHub::start().await;
    let lead: Agent = t.create_team("team-lead").await.json().await.unwrap();
    let mate: Agent = t.create_team("team-mate").await.json().await.unwrap();
    let solo: Agent = t.create("solo-mate").await.json().await.unwrap();
    let request = json!({"planner": lead.id, "request": "team boundary", "team": [mate.id]});
    let wrong = t.post("/v1/works")
        .json(&json!({"planner": lead.id, "request": "team boundary", "team": [solo.id]}))
        .send().await.unwrap();
    assert_eq!(wrong.status(), StatusCode::CONFLICT);
    let response = t.post("/v1/works").json(&request).send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run: crossagents_core::Run = serde_json::from_str(&body).unwrap();
    let work = run.work_id.expect("first round has a work group");
    let store = t.hub.bus.store();
    assert_eq!(store.team_work(lead.id).await.unwrap(), Some(work));
    assert_eq!(store.team_work(mate.id).await.unwrap(), Some(work));
    assert_eq!(store.team_work(solo.id).await.unwrap(), None);
    assert_eq!(store.session_domain(solo.id).await.unwrap(), crossagents_core::SessionDomain::Solo);
    let token = t.hub.issue_agent_token(lead.id).await;
    let response = t.client.get(t.url("/v1/me/tools")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let tools: Value = response.json().await.unwrap();
    assert!(tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "whoami"));
    assert!(!tools["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "work_start"));
    let response = t.client.post(t.url("/v1/me/tools/agent_get")).bearer_auth(&token)
        .json(&json!({"name": solo.id})).send().await.unwrap();
    assert!(!response.status().is_success());
    let another: Agent = t.create_team("other-lead").await.json().await.unwrap();
    let response = t.post("/v1/works")
        .json(&json!({"planner": another.id, "request": "new group", "team": [mate.id]}))
        .send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let second_work = crossagents_core::Work {
        id: crossagents_core::WorkId::new(), title: "Independent group".into(),
        repo: another.cwd.clone(), lead: another.id, team: vec![],
        team_permission: None,
        created_at: chrono::Utc::now(), updated_at: chrono::Utc::now(), archived_at: None,
    };
    store.insert_work(&second_work).await.unwrap();
    let second_token = t.hub.issue_agent_token(another.id).await;
    let note_url = t.url("/v1/me/tools/note_write");
    t.client.post(&note_url).bearer_auth(&token).json(&json!({"scope":"team","key":"decision","text":"first"}))
        .send().await.unwrap().error_for_status().unwrap();
    let response = t.client.post(t.url("/v1/me/tools/note_read")).bearer_auth(&second_token)
        .json(&json!({"scope":"team","key":"decision"})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    t.client.post(&note_url).bearer_auth(&second_token).json(&json!({"scope":"team","key":"decision","text":"second"}))
        .send().await.unwrap().error_for_status().unwrap();
    let notes: Value = t.get("/v1/notes?scope=team").send().await.unwrap().json().await.unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().len(), 2);
    let roster: Value = t.get("/v1/agents").send().await.unwrap().json().await.unwrap();
    let solo_entry = roster["agents"].as_array().unwrap().iter().find(|entry| entry["id"] == json!(solo.id)).unwrap();
    assert_eq!(solo_entry["session_domain"], "solo");
    assert_eq!(solo_entry["team_work_id"], Value::Null);

    let task = crossagents_core::TaskId::new();
    let claim = crossagents_core::AgentClaim::new(mate.id, run.id, Some(task), crossagents_core::ClaimRole::Worker, false);
    store.claim_agent(&claim).await.unwrap();
    let task_token = t.hub.issue_agent_token(mate.id).await;
    assert_eq!(t.client.get(t.url("/v1/me/tools")).bearer_auth(&task_token).send().await.unwrap().status(), StatusCode::OK);
    store.release_agent(mate.id, run.id).await.unwrap();
    assert_eq!(t.client.get(t.url("/v1/me/tools")).bearer_auth(&task_token).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    t.post(&format!("/v1/works/{work}/archive")).json(&json!({"archived":true}))
        .send().await.unwrap().error_for_status().unwrap();
    let response = t.client.get(t.url("/v1/me/tools")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn profile_route_is_deleted_and_agent_has_no_legacy_fields() {
    let t = TestHub::start().await;
    let resp = t.create("ada").await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let ada: Value = resp.json().await.unwrap();
    assert!(ada.get("profile").is_none(), "{ada}");
    assert!(ada.get("role").is_none(), "{ada}");
    assert!(ada.get("node").is_none(), "{ada}");

    let path = format!("/v1/agents/{}/profile", ada["id"].as_str().unwrap());
    t.post_expect(&path, json!({}), 404).await;
}
