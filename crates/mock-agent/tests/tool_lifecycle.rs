//! The real runtime-host adoption path preserves the Hub's tool session instance.

mod common;

use common::{MOCK_AGENT, TestHub, crossagents_bin, hub_permit, mock_plugins, wait_limit};
use crossagents_api_types::{ToolCallDetailResponse, Transcript, TranscriptItem};
use crossagents_core::tool_lifecycle::{ToolCallKey, ToolLifecycle, ToolOutcome};
use crossagents_core::{Agent, DriverKind, EventKind, MessageId};
use crossagents_hub::{HubConfig, Paths};
use crossagents_plugins::PluginConfig;
use serde_json::json;

async fn start(home: tempfile::TempDir) -> TestHub {
    let paths = Paths::new(home.path());
    let mut config = HubConfig::new(paths.clone(), 0);
    config.plugins = mock_plugins();
    config.plugins.insert(
        "codex".into(),
        PluginConfig {
            driver: Some(DriverKind::CodexNative),
            native_command: vec![MOCK_AGENT.into(), "app-server".into()],
            ..Default::default()
        },
    );
    config.mcp_command = Some(vec![]);
    config.runtime_host = Some(vec![
        crossagents_bin().display().to_string(),
        "runtime-host".into(),
    ]);
    let permit = hub_permit().await;
    let hub = crossagents_hub::start(config).await.unwrap();
    common::seed_accounts(&hub, home.path(), &["codex"]).await;
    let base = format!("http://{}", hub.addr);
    TestHub {
        hub,
        client: reqwest::Client::new(),
        base,
        paths,
        home,
        permit,
    }
}

async fn completed(t: &TestHub, id: MessageId) {
    tokio::time::timeout(wait_limit(), async {
        loop {
            if t.events("").await.iter().any(|event| {
                matches!(&event.kind,
                EventKind::AgentTurnCompleted { message_id, .. } if *message_id == id)
            }) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("turn completion was not persisted");
}

async fn call_key(t: &TestHub, agent: &Agent, message: MessageId) -> ToolCallKey {
    let transcript: Transcript = t
        .get(&format!("/v1/agents/{}/transcript?slim=true", agent.id))
        .await
        .json()
        .await
        .unwrap();
    let turn = transcript
        .turns()
        .find(|turn| turn.message_id == message)
        .unwrap();
    let calls = turn
        .items
        .iter()
        .filter_map(|item| match item {
            TranscriptItem::ToolCall {
                key: Some(key),
                lifecycle,
                ..
            } => Some((key, lifecycle)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 1, "{turn:?}");
    let (key, lifecycle) = calls[0];
    assert!(matches!(
        lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Succeeded { .. }
        }
    ));
    let lazy: ToolCallDetailResponse = t
        .client
        .get(format!(
            "{}/v1/agents/{}/turns/{message}/tools/{}",
            t.base, agent.id, key.vendor_call_id
        ))
        .bearer_auth(&t.hub.token)
        .query(&[("target", "key")])
        .query(&[("session_instance_id", key.session_instance_id)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lazy.key.as_ref(), Some(key));
    assert_eq!(&lazy.lifecycle, lifecycle);
    key.clone()
}

#[tokio::test]
async fn running_host_adoption_keeps_the_physical_tool_scope_and_real_turn_mapping() {
    let t = start(tempfile::tempdir().unwrap()).await;
    let agent: Agent = t.post("/v1/agents", json!({"name":"fixture","plugin":"codex","model":"mock-codex","cwd":t.home.path(),"config":{"permission":"bypass"}})).await.error_for_status().unwrap().json().await.unwrap();
    let sent = t.send(agent.id, "[tool]").await;
    let first: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
    completed(&t, first).await;
    let first_key = call_key(&t, &agent, first).await;

    let mut watch = t.watch().await;
    let sent = t.send(agent.id, "[sleep 10000] [tool]").await;
    let second: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
    watch.until("durable vendor turn correlation", |event| matches!(&event.kind,
        EventKind::AgentToolTurn { message_id, vendor_turn_id: Some(_), .. } if *message_id == second)).await;
    drop(watch);
    let runtimes = t.paths.runtimes();
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    assert_eq!(crossagents_drivers::host::records(&runtimes).len(), 1);
    let t = start(t.home).await;
    completed(&t, second).await;
    let second_key = call_key(&t, &agent, second).await;
    assert_ne!(first_key.message_id, second_key.message_id);
    assert_eq!(
        first_key.session_instance_id,
        second_key.session_instance_id
    );
    assert!(t.events("").await.iter().any(|event| matches!(&event.kind,
        EventKind::AgentAdopted { id, message_id: Some(message_id) } if *id == agent.id && *message_id == second)));
    assert_eq!(call_key(&t, &agent, first).await, first_key);
    let sent = t.send(agent.id, "[tool]").await;
    let third: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
    completed(&t, third).await;
    assert_eq!(
        call_key(&t, &agent, third).await.session_instance_id,
        first_key.session_instance_id
    );

    let stopped = t.post("/v1/shutdown?stop_agents=true", json!({})).await;
    assert_eq!(stopped.status(), 202);
    t.hub.wait().await.unwrap();
    let deadline = std::time::Instant::now() + wait_limit();
    while !crossagents_drivers::host::records(&runtimes).is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "runtime host still running"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}
