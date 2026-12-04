//! The guarded permission callback is exercised over the actual Codex JSON-RPC
//! fixture, with Hub HTTP/SSE and the durable SQLite receipt.
mod common;

use common::{MOCK_AGENT, TestHub, Watcher};
use crossagents_api_types::EventKind;
use crossagents_core::tool_lifecycle::{
    ApprovalDenialReason, ApprovalGrantReason, ApprovalResolution, ApprovalScope,
};
use crossagents_core::{Agent, DriverKind, HumanItem, HumanItemStatus};
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};

async fn start() -> TestHub {
    TestHub::start_with(|config| {
        config.plugins.insert(
            "codex".into(),
            PluginConfig {
                driver: Some(DriverKind::CodexNative),
                native_command: vec![MOCK_AGENT.into(), "app-server".into()],
                ..PluginConfig::default()
            },
        );
    })
    .await
}

async fn guarded(t: &TestHub, policy: Value) -> Agent {
    t.post(
        "/v1/agents",
        json!({
            "name": "guarded",
            "plugin": "codex",
            "model": "mock-codex",
            "cwd": t.home.path(),
            "config": { "permission": "guard", "policy": policy }
        }),
    )
    .await
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap()
}

async fn ask_marker(t: &TestHub, watcher: &mut Watcher, agent: &Agent) -> HumanItem {
    t.send(agent.id, "[tool-marker]").await;
    let event = watcher
        .until("actual vendor request", |event| {
            matches!(&event.kind, EventKind::HumanAsked { item } if item.from == agent.id)
        })
        .await;
    match event.kind {
        EventKind::HumanAsked { item } => item,
        _ => unreachable!(),
    }
}

async fn answer(t: &TestHub, item: &HumanItem, answer: &str) -> reqwest::Response {
    t.post(&format!("/v1/questions/{}/answer", item.id), json!({ "answer": answer }))
        .await
}

#[tokio::test]
async fn real_deadline_expires_without_a_sweep_and_late_allow_never_executes() {
    let t = start().await;
    let agent = guarded(&t, json!({"human_ask": "timeout", "ask_timeout_minutes": 0.02})).await;
    let mut w = t.watch().await;
    let item = ask_marker(&t, &mut w, &agent).await;

    let terminal = w.until("approval deadline", |event| {
        matches!(&event.kind, EventKind::HumanAnswered { item: decided }
            if decided.id == item.id && decided.status == HumanItemStatus::Defaulted)
    }).await;
    let EventKind::HumanAnswered { item: expired } = terminal.kind else { unreachable!() };
    let elapsed = expired.answered_at.unwrap() - item.timeout_at.unwrap();
    assert!(elapsed >= chrono::Duration::zero());
    // The old 30-second watch tick cannot satisfy this.
    assert!(elapsed < chrono::Duration::seconds(10), "{elapsed}");
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    w.find("turn finished after expiry", common::turn_completed).await;
    let store = t.hub.bus.store();
    let record = store.approval_for_card(&item.id).await.unwrap().unwrap();
    assert_eq!(record.receipt.resolution(), Some(ApprovalResolution::Denied {
        reason: ApprovalDenialReason::Expired,
    }));
    assert_eq!(store.get_human_item(&item.id).await.unwrap(), expired);
    assert!(!t.home.path().join(".github/approval-marker").exists());
    let open: Value = t.get("/v1/questions").await.json().await.unwrap();
    assert!(open["items"].as_array().unwrap().iter().all(|entry| entry["id"] != item.id));
}

#[tokio::test]
async fn competing_answers_have_one_winner_and_only_allow_executes() {
    let t = start().await;
    let agent = guarded(&t, json!({"human_ask": "allow"})).await;
    let mut w = t.watch().await;
    let item = ask_marker(&t, &mut w, &agent).await;
    let id = &item.id;
    let open: Value = t.get("/v1/questions").await.json().await.unwrap();
    assert!(open["items"].as_array().unwrap().iter().any(|entry| entry["id"] == *id));

    let (allowed, denied) = tokio::join!(answer(&t, &item, "允许"), answer(&t, &item, "拒绝"));
    assert!(matches!((allowed.status().as_u16(), denied.status().as_u16()), (200,409) | (409,200)));
    let allowed = allowed.status().is_success();
    w.find("turn finished after decision", common::turn_completed).await;
    let record = t.hub.bus.store().approval_for_card(id).await.unwrap().unwrap();
    let expected = if allowed {
        ApprovalResolution::Allowed { reason: ApprovalGrantReason::Human, scope: ApprovalScope::Once }
    } else {
        ApprovalResolution::Denied { reason: ApprovalDenialReason::Human }
    };
    assert_eq!(record.receipt.resolution(), Some(expected));
    assert_eq!(t.home.path().join(".github/approval-marker").exists(), allowed);
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    assert_eq!(t.hub.bus.store().approval_for_card(id).await.unwrap().unwrap().receipt.resolution(), Some(expected));

    // The next request has a fresh identity and is independently authorized.
    if allowed {
        std::fs::remove_file(t.home.path().join(".github/approval-marker")).unwrap();
    }
    let second = ask_marker(&t, &mut w, &agent).await;
    assert_ne!(&second.id, id);
    assert_eq!(answer(&t, &second, "允许").await.status(), 200);
    w.turn_completed().await;
    let store = t.hub.bus.store();
    let second_record = store.approval_for_card(&second.id).await.unwrap().unwrap();
    assert_ne!(second_record.receipt.key(), record.receipt.key());
    assert_eq!(second_record.receipt.resolution(), Some(ApprovalResolution::Allowed {
        reason: ApprovalGrantReason::Human,
        scope: ApprovalScope::Once,
    }));
    assert!(t.home.path().join(".github/approval-marker").exists());
}

#[tokio::test]
async fn dismissal_is_terminal_and_never_executes_the_marker() {
    let t = start().await;
    let agent = guarded(&t, json!({})).await;
    let mut w = t.watch().await;
    let item = ask_marker(&t, &mut w, &agent).await;
    assert_eq!(t.post(&format!("/v1/questions/{}/dismiss", item.id), json!({})).await.status(), 204);
    w.find("turn finished after dismissal", common::turn_completed).await;
    assert_eq!(answer(&t, &item, "允许").await.status(), 409);
    let store = t.hub.bus.store();
    assert_eq!(store.approval_for_card(&item.id).await.unwrap().unwrap().receipt.resolution(),
        Some(ApprovalResolution::Denied { reason: ApprovalDenialReason::Dismissed }));
    assert!(!t.home.path().join(".github/approval-marker").exists());
}
