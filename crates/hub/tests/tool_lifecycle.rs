//! Real vendor JSON-RPC subprocesses, Hub HTTP, SQLite and transcript projections.

use std::time::Duration;

use crossagents_api_types::{
    SendMessageResponse, ToolCallDetailResponse, Transcript, TranscriptItem,
};
use crossagents_core::event::ToolOrphanReason;
use crossagents_core::tool_lifecycle::{ToolCallKey, ToolLifecycle, ToolOutcome};
use crossagents_core::{Agent, DriverKind, EventKind, MessageId};
use crossagents_hub::{HubConfig, Paths, RunningHub};
use reqwest::Client;
use serde_json::json;

const FIXTURE: &str = r#"
import json, sys, subprocess

def send(message):
    print(json.dumps(message), flush=True)

def update(**values):
    send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'fixture-session','update':values}})

for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method == 'initialize':
        result = {'protocolVersion':1,'agentCapabilities':{'loadSession':True}}
    elif method in ['session/new','session/load']:
        result = {'sessionId':'fixture-session'}
    elif method == 'session/prompt':
        assert request['params']['sessionId'] == 'fixture-session'
        # ACP sends Hub instructions before the user's prompt on a fresh process.
        text = request['params']['prompt'][-1]['text']
        assert text in ('first', 'second', 'disconnect'), text
        update(sessionUpdate='tool_call_update', toolCallId='orphan', status='completed')
        update(sessionUpdate='tool_call', toolCallId='reused', title='fixture command', kind='execute', status='in_progress')
        update(sessionUpdate='tool_call', toolCallId='reused', title='fixture command', kind='execute', status='in_progress')
        if text == 'disconnect':
            sys.exit(0)
        process = subprocess.run([sys.executable, '-c', 'print(' + repr(text) + ')'], capture_output=True, text=True, check=True)
        content = [{'type':'content','content':{'type':'text','text':process.stdout}}]
        update(sessionUpdate='tool_call_update', toolCallId='reused', content=content)
        update(sessionUpdate='tool_call_update', toolCallId='reused', status='completed', content=content)
        update(sessionUpdate='tool_call_update', toolCallId='reused', status='in_progress')
        result = {'stopReason':'end_turn'}
    else:
        continue
    send({'jsonrpc':'2.0','id':request['id'],'result':result})
"#;

const CODEX_FIXTURE: &str = r#"
import json, sys, subprocess
if '--version' in sys.argv:
    print('codex 0.100.0')
    sys.exit(0)

def send(message):
    print(json.dumps(message), flush=True)

def note(method, **params):
    send({'jsonrpc':'2.0','method':method,'params':dict(threadId='fixture-thread', **params)})

def answer(request, result):
    send({'jsonrpc':'2.0','id':request['id'],'result':result})

def item(turn, status, output=None, code=None, call='reused', method='item/completed'):
    value = dict(id=call, type='commandExecution', command='echo fixture', status=status)
    if output is not None: value['aggregatedOutput'] = output
    if code is not None: value['exitCode'] = code
    note(method, turnId=turn, item=value)

first_result = None
counter = 0
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request.get('method')
    if method == 'initialize':
        answer(request, {'userAgent':'fixture-codex'})
    elif method in ['thread/start','thread/resume']:
        answer(request, {'thread':{'id':'fixture-thread','turns':[]}})
    elif method == 'turn/start':
        counter += 1
        turn = 'turn-' + str(counter)
        answer(request, {'turn':{'id':turn,'status':'inProgress'}})
        note('turn/started', turn={'id':turn,'status':'inProgress'})
        item(turn, 'inProgress', method='item/started')
        item(turn, 'inProgress', method='item/started')
        word, code = ('first',7) if counter == 1 else ('second',0)
        result = subprocess.run([sys.executable,'-c','print(' + repr(word) + '); raise SystemExit(' + str(code) + ')'], text=True, capture_output=True)
        note('item/commandExecution/outputDelta', turnId=turn, itemId='reused', delta=result.stdout)
        if counter == 1:
            first_result = result
        else:
            item('turn-1', 'failed', first_result.stdout, first_result.returncode)
            item('turn-1', 'inProgress', method='item/started')
            note('turn/completed', turn={'id':'turn-1','status':'completed'})
            item('unknown', 'completed', 'orphan', 0)
            item(turn, 'completed', result.stdout, result.returncode)
        note('turn/completed', turn={'id':turn,'status':'completed'})
    else:
        answer(request, {})
"#;

fn config(paths: Paths) -> HubConfig {
    let mut config = HubConfig::new(paths, 0);
    config.plugins.insert(
        "tool-fixture".into(),
        crossagents_plugins::PluginConfig {
            driver: Some(DriverKind::AcpGeneric),
            command: vec!["python3".into(), "-u".into(), "-c".into(), FIXTURE.into()],
            ..Default::default()
        },
    );
    config
}

fn url(hub: &RunningHub, path: &str) -> String {
    format!("http://{}{path}", hub.addr)
}

async fn transcript(client: &Client, hub: &RunningHub, agent: &Agent, slim: bool) -> Transcript {
    client
        .get(url(
            hub,
            &format!("/v1/agents/{}/transcript?slim={slim}", agent.id),
        ))
        .bearer_auth(&hub.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn send(client: &Client, hub: &RunningHub, agent: &Agent, text: &str) -> MessageId {
    let response: SendMessageResponse = client
        .post(url(hub, &format!("/v1/agents/{}/messages", agent.id)))
        .bearer_auth(&hub.token)
        .json(&json!({"text":text}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if transcript(client, hub, agent, false)
                .await
                .turns()
                .any(|turn| turn.message_id == response.message_id && turn.completed_at.is_some())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("fixture turn did not finish");
    response.message_id
}

async fn assert_projections(
    client: &Client,
    hub: &RunningHub,
    agent: &Agent,
    message: MessageId,
) -> ToolCallDetailResponse {
    let full = transcript(client, hub, agent, false).await;
    let slim = transcript(client, hub, agent, true).await;
    let turn = full
        .turns()
        .find(|turn| turn.message_id == message)
        .unwrap();
    let slim_turn = slim
        .turns()
        .find(|turn| turn.message_id == message)
        .unwrap();
    let calls = turn
        .items
        .iter()
        .filter(|item| matches!(item, TranscriptItem::ToolCall { .. }))
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 1, "duplicate starts or orphan created a card");
    let TranscriptItem::ToolCall {
        key,
        lifecycle,
        output,
        ..
    } = calls[0]
    else {
        unreachable!()
    };
    let slim_call = slim_turn
        .items
        .iter()
        .find(|item| matches!(item, TranscriptItem::ToolCall { .. }))
        .unwrap();
    assert!(
        matches!(slim_call, TranscriptItem::ToolCall { key: slim_key, lifecycle: slim_lifecycle, .. } if slim_key == key && slim_lifecycle == lifecycle)
    );
    let instance = json!(key.as_ref().unwrap().session_instance_id);
    let instance = instance.as_str().unwrap();
    let lazy: ToolCallDetailResponse = client
        .get(url(
            hub,
            &format!(
                "/v1/agents/{}/turns/{message}/tools/reused?target=key&session_instance_id={instance}",
                agent.id
            ),
        ))
        .bearer_auth(&hub.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(&lazy.key, key);
    assert_eq!(&lazy.lifecycle, lifecycle);
    assert_eq!(&lazy.output, output);
    lazy
}

async fn assert_acp_ledger(hub: &RunningHub, agent: &Agent, message: MessageId) -> ToolCallKey {
    let events = hub
        .bus
        .store()
        .agent_events(agent.id, 0, 500)
        .await
        .unwrap();
    let starts = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::AgentToolObserved {
                key, started: true, ..
            } if key.message_id == message => Some((event.seq, key)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        starts.len(), 1,
        "expected one persisted start for {message}; events: {events:#?}"
    );
    let (start_seq, key) = starts[0];
    assert_eq!(key.vendor_call_id, "reused");
    assert!(events.iter().any(|event| event.seq < start_seq && matches!(&event.kind,
        EventKind::AgentToolSession { session_instance_id, vendor_session_id: Some(session), message_id: None, .. }
            if *session_instance_id == key.session_instance_id && session == "fixture-session")),
        "missing persisted ACP session binding: {events:#?}");
    assert!(events.iter().any(|event| event.seq < start_seq && matches!(&event.kind,
        EventKind::AgentToolTurn { session_instance_id, message_id, vendor_turn_id: None, .. }
            if *session_instance_id == key.session_instance_id && *message_id == message)),
        "missing persisted serial turn binding: {events:#?}");
    let turn_seq = events
        .iter()
        .find(|event| matches!(&event.kind,
            EventKind::AgentTurnStarted { message_id, .. } if *message_id == message))
        .unwrap()
        .seq;
    assert!(turn_seq < start_seq);
    assert!(events.iter().any(|event| turn_seq < event.seq && event.seq < start_seq && matches!(&event.kind,
        EventKind::AgentToolOrphan { session_instance_id, vendor_session_id: Some(session), vendor_call_id: Some(call), vendor_request_id: Some(_), reason: ToolOrphanReason::MissingStart, .. }
            if *session_instance_id == key.session_instance_id && session == "fixture-session" && call == "orphan")),
        "orphan must be rejected with a matched session and turn: {events:#?}");
    key.clone()
}

#[tokio::test]
async fn durable_reused_calls_orphans_disconnect_and_reopen() {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::new(home.path());
    let hub = crossagents_hub::start(config(paths.clone())).await.unwrap();
    let client = Client::new();
    let agent: Agent = client
        .post(url(&hub, "/v1/agents"))
        .bearer_auth(&hub.token)
        .json(&json!({"name":"fixture","plugin":"tool-fixture","cwd":home.path()}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let first = send(&client, &hub, &agent, "first").await;
    let first_key = assert_acp_ledger(&hub, &agent, first).await;
    let second = send(&client, &hub, &agent, "second").await;
    let second_key = assert_acp_ledger(&hub, &agent, second).await;
    let before = assert_projections(&client, &hub, &agent, first).await;
    let second_detail = assert_projections(&client, &hub, &agent, second).await;
    assert_eq!(before.key.as_ref(), Some(&first_key));
    assert_eq!(second_detail.key.as_ref(), Some(&second_key));
    assert_success(&before, "first\n");
    assert_success(&second_detail, "second\n");
    assert_ne!(before.key, second_detail.key);
    assert_eq!(
        before.key.as_ref().unwrap().session_instance_id,
        second_detail.key.as_ref().unwrap().session_instance_id
    );

    let disconnected = send(&client, &hub, &agent, "disconnect").await;
    let disconnected_key = assert_acp_ledger(&hub, &agent, disconnected).await;
    let disconnected_detail = assert_projections(&client, &hub, &agent, disconnected).await;
    assert_eq!(disconnected_detail.key.as_ref(), Some(&disconnected_key));
    assert!(matches!(
        disconnected_detail.lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown { .. }
        }
    ));
    let evidence = hub
        .bus
        .store()
        .agent_events(agent.id, 0, 500)
        .await
        .unwrap();
    assert!(evidence.iter().any(|event| matches!(&event.kind, EventKind::AgentToolOrphan { vendor_call_id: Some(id), .. } if id == "orphan")));
    hub.shutdown();
    hub.wait().await.unwrap();

    let hub = crossagents_hub::start(config(paths)).await.unwrap();
    assert_eq!(
        assert_projections(&client, &hub, &agent, first).await,
        before
    );
    assert_eq!(
        assert_projections(&client, &hub, &agent, disconnected).await,
        disconnected_detail
    );
    let fresh = send(&client, &hub, &agent, "second").await;
    let fresh_key = assert_acp_ledger(&hub, &agent, fresh).await;
    let fresh_detail = assert_projections(&client, &hub, &agent, fresh).await;
    assert_eq!(fresh_detail.key.as_ref(), Some(&fresh_key));
    assert_success(&fresh_detail, "second\n");
    assert_ne!(
        fresh_detail.key.unwrap().session_instance_id,
        before.key.unwrap().session_instance_id
    );
    hub.shutdown();
    hub.wait().await.unwrap();
}

fn assert_success(detail: &ToolCallDetailResponse, output: &str) {
    assert!(matches!(
        detail.lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded { .. }
        }
    ));
    assert_eq!(detail.output.as_deref(), Some(output));
}

#[tokio::test]
async fn actual_codex_wire_late_old_terminal_does_not_settle_reused_item_in_new_turn() {
    use crossagents_core::tool_lifecycle::{FailureEvidence, UnknownEvidence};
    let home = tempfile::tempdir().unwrap();
    let mut config = HubConfig::new(Paths::new(home.path()), 0);
    config.plugins.insert(
        "codex-evidence-fixture".into(),
        crossagents_plugins::PluginConfig {
            driver: Some(DriverKind::CodexNative),
            native_command: vec![
                "python3".into(),
                "-u".into(),
                "-c".into(),
                CODEX_FIXTURE.into(),
            ],
            ..Default::default()
        },
    );
    let hub = crossagents_hub::start(config).await.unwrap();
    let client = Client::new();
    let agent: Agent = client
        .post(url(&hub, "/v1/agents"))
        .bearer_auth(&hub.token)
        .json(&json!({"name":"codex-fixture","plugin":"codex-evidence-fixture","cwd":home.path()}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let first = send(&client, &hub, &agent, "first").await;
    let before = assert_projections(&client, &hub, &agent, first).await;
    assert_eq!(
        before.lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::TurnEndedWithoutCompletion
            }
        }
    );
    assert_eq!(before.output.as_deref(), Some("first\n"));
    let second = send(&client, &hub, &agent, "second").await;
    let after = assert_projections(&client, &hub, &agent, first).await;
    let current = assert_projections(&client, &hub, &agent, second).await;
    assert_eq!(before.key, after.key);
    assert_ne!(after.key, current.key);
    assert_eq!(
        after.lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Failed {
                evidence: FailureEvidence::VendorExit {
                    driver: DriverKind::CodexNative,
                    code: std::num::NonZeroI32::new(7).unwrap()
                }
            }
        }
    );
    assert_eq!(after.output.as_deref(), Some("first\n"));
    assert_success(&current, "second\n");
    let events = hub
        .bus
        .store()
        .agent_events(agent.id, 0, 500)
        .await
        .unwrap();
    assert!(events.iter().any(|event| matches!(&event.kind, EventKind::AgentToolOrphan { vendor_turn_id: Some(turn), .. } if turn == "unknown")));
    hub.shutdown();
    hub.wait().await.unwrap();
}

// A genuine Hub process can disappear after recording execution start. It has
// no opportunity to record an outcome. Recovery must settle that same identity.
#[tokio::test]
#[ignore = "started by the abrupt MCP Hub recovery test"]
async fn mcp_recovery_hub_child() {
    let home =
        std::path::PathBuf::from(std::env::var_os("CROSSAGENTS_MCP_RECOVERY_FIXTURE").unwrap());
    let hub = crossagents_hub::start(HubConfig::new(Paths::new(&home), 0))
        .await
        .unwrap();
    let client = Client::new();
    let agent: Agent = client
        .post(url(&hub, "/v1/agents"))
        .bearer_auth(&hub.token)
        .json(&json!({"name":"mcp-crash-fixture","plugin":"claude","cwd":home}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = hub.issue_agent_token(agent.id).await;
    let ready = json!({"agent":agent.id,"url":format!("http://{}",hub.addr),"hub_token":hub.token,"agent_token":token});
    std::fs::write(home.join("mcp-fixture-ready.json"), ready.to_string()).unwrap();
    hub.wait().await.unwrap();
}

#[tokio::test]
async fn abrupt_hub_restart_settles_unfinished_mcp_execution_without_replaying_it() {
    use crossagents_core::Store;
    use crossagents_core::tool_lifecycle::{McpRequestId, UnknownEvidence};
    use std::process::Stdio;
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::new(home.path());
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "mcp_recovery_hub_child",
            "--nocapture",
        ])
        .env("CROSSAGENTS_MCP_RECOVERY_FIXTURE", home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ready: serde_json::Value = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(bytes) = std::fs::read(home.path().join("mcp-fixture-ready.json"))
                && let Ok(ready) = serde_json::from_slice(&bytes)
            {
                break ready;
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "fixture Hub exited early"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("fixture Hub did not start");
    let agent: crossagents_core::AgentId = serde_json::from_value(ready["agent"].clone()).unwrap();
    let base = ready["url"].as_str().unwrap();
    let token = ready["agent_token"].as_str().unwrap();
    let client = Client::new();
    let viewer = client
        .get(format!("{base}/v1/events?live=true&browser=true"))
        .bearer_auth(ready["hub_token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let request_id = McpRequestId::new();
    let wire_id = serde_json::to_value(request_id).unwrap();
    let request = client
        .post(format!("{base}/v1/me/tools/browser_tabs"))
        .bearer_auth(token)
        .header("x-crossagents-mcp-request-id", wire_id.as_str().unwrap())
        .json(&json!({}));
    let pending = tokio::spawn(async move { request.send().await });
    let store = crossagents_store_sqlite::SqliteStore::open(&paths.db())
        .await
        .unwrap();
    let execution = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let events = store.events_since(0, 1000).await.unwrap();
            let execution = events.iter().find_map(|event| match &event.kind {
                EventKind::AgentMcpExecution { key, lifecycle:ToolLifecycle::Running, .. } if key.request.request_id == request_id => Some(key.clone()),
                _ => None,
            });
            if events.iter().any(|event| matches!(&event.kind, EventKind::BrowserRequest { agent: caller, tool, .. } if caller.id == agent && tool == "browser_tabs"))
                && let Some(execution) = execution { break execution; }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }).await.expect("actual execution did not begin");
    store.close().await;
    child.kill().await.unwrap();
    drop(viewer);
    assert!(
        pending.await.unwrap().is_err(),
        "an interrupted HTTP request must not return success"
    );
    let hub = crossagents_hub::start(HubConfig::new(paths, 0))
        .await
        .unwrap();
    let events = hub.bus.store().agent_events(agent, 0, 1000).await.unwrap();
    let actual = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::AgentMcpExecution { key, lifecycle, .. } if key == &execution => {
                Some(*lifecycle)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        vec![
            ToolLifecycle::Running,
            ToolLifecycle::Terminal {
                outcome: ToolOutcome::Unknown {
                    evidence: UnknownEvidence::HubRestart
                }
            }
        ]
    );
    let token = hub.issue_agent_token(agent).await;
    let replay = client
        .post(url(&hub, "/v1/me/tools/browser_tabs"))
        .bearer_auth(token)
        .header("x-crossagents-mcp-request-id", wire_id.as_str().unwrap())
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 504);
    let events = hub.bus.store().agent_events(agent, 0, 1000).await.unwrap();
    assert_eq!(events.iter().filter(|event| matches!(&event.kind, EventKind::AgentMcpExecution { key, .. } if key.request.request_id == request_id)).count(), 2);
    hub.shutdown();
    hub.wait().await.unwrap();
}
