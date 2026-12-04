//! Real Codex guard, approval card, and durable receipt fixture.
use super::{TestHub, Watcher};
use crossagents_core::human::ApprovalRecord;
use crossagents_core::tool_lifecycle::{
    ApprovalKey, ApprovalResolution, DeliveryEvidence, ProtocolToolCallLink,
};
use crossagents_core::{
    Agent, AgentId, EventKind, HumanAction, HumanItem, MessageId, PermissionDecision, StopReason,
};
use serde_json::{Value, json};

pub async fn start() -> TestHub {
    TestHub::start_with(super::native::codex).await
}

pub async fn guarded(t: &TestHub, policy: Value) -> Agent {
    create_guarded(t, "guarded", None, json!({ "policy": policy })).await
}

pub async fn guarded_with_account(t: &TestHub, policy: Value) -> Agent {
    let account = t
        .post_json_expect(
            "/v1/accounts",
            json!({"id": "approval-fixture", "provider": "codex"}),
            201,
        )
        .await;
    create_guarded(
        t,
        "guarded-with-account",
        Some("Approval with account"),
        json!({ "account": account["id"], "policy": policy }),
    )
    .await
}

pub async fn create_guarded(
    t: &TestHub,
    name: &str,
    topic: Option<&str>,
    mut config: Value,
) -> Agent {
    config["permission"] = json!("guard");
    t.post_expect(
        "/v1/agents",
        json!({
            "name": name,
            "topic": topic,
            "plugin": "codex",
            "model": "mock-codex",
            "cwd": t.home.path(),
            "config": config
        }),
        201,
    )
    .await
    .json()
    .await
    .unwrap()
}

pub async fn ask_marker(t: &TestHub, watcher: &mut Watcher, agent: &Agent) -> HumanItem {
    ask_approval(t, watcher, agent.id, "[tool-marker]").await.1
}

/// Wait for the real approval, failing immediately if this native turn ends or cannot start.
pub async fn ask_approval(
    t: &TestHub,
    w: &mut Watcher,
    id: AgentId,
    prompt: &str,
) -> (MessageId, HumanItem) {
    let message = send_turn(t, id, prompt).await;
    let event = w
        .until(prompt, |event| {
            matches!(&event.kind, EventKind::HumanAsked { item } if item.from == id)
                || matches!(&event.kind, EventKind::AgentError { id: agent, .. } if *agent == id)
                || matches!(&event.kind, EventKind::AgentTurnCompleted { id: agent, message_id, .. }
                if *agent == id && *message_id == message)
        })
        .await;
    match event.kind {
        EventKind::HumanAsked { item } => (message, item),
        kind => panic!(
            "expected native approval for {prompt}, observed {kind:?}; output: {}",
            w.output()
        ),
    }
}

async fn send_turn(t: &TestHub, id: AgentId, prompt: &str) -> MessageId {
    let sent = t.send(id, prompt).await;
    serde_json::from_value(sent["message_id"].clone()).unwrap()
}

pub async fn answer(t: &TestHub, item: &HumanItem, answer: &str) -> reqwest::Response {
    t.post(
        &format!("/v1/questions/{}/answer", item.id),
        json!({ "answer": answer }),
    )
    .await
}

/// A configured native guard, before or after the fixture actually asks for approval.
pub async fn session(policy: Value) -> (TestHub, Agent, Watcher) {
    let hub = start().await;
    let agent = guarded(&hub, policy).await;
    let watch = hub.watch().await;
    (hub, agent, watch)
}

pub async fn asked(policy: Value) -> (TestHub, Agent, Watcher, HumanItem) {
    let (hub, agent, mut watch) = session(policy).await;
    let item = ask_marker(&hub, &mut watch, &agent).await;
    (hub, agent, watch, item)
}

pub async fn receipt(t: &TestHub, id: &str) -> ApprovalRecord {
    t.hub
        .bus
        .store()
        .approval_for_card(id)
        .await
        .unwrap()
        .unwrap()
}

pub async fn assert_resolution(
    t: &TestHub,
    item: &HumanItem,
    expected: ApprovalResolution,
) -> ApprovalRecord {
    let record = receipt(t, &item.id).await;
    assert_eq!(record.receipt.resolution(), Some(expected));
    record
}

pub async fn written_denial(
    w: &mut Watcher,
    key: &ApprovalKey,
    message: Option<MessageId>,
) -> ProtocolToolCallLink {
    let delivered = w.find("vendor denial written", |event| {
        matches!(&event.kind, EventKind::AgentApprovalDelivered { key: observed, delivery, link, .. }
            if observed == key && delivery.action == PermissionDecision::Deny
                && delivery.evidence == DeliveryEvidence::Written
                && message.is_none_or(|id| link.as_ref().is_some_and(|link| link.call().message_id == id)))
    }).await;
    let EventKind::AgentApprovalDelivered {
        link: Some(link), ..
    } = delivered.kind
    else {
        panic!("missing tool link for written denial: {:?}", delivered.kind)
    };
    link
}

pub async fn open_questions(t: &TestHub) -> Vec<Value> {
    t.get_json("/v1/questions").await["items"]
        .as_array()
        .unwrap()
        .clone()
}

pub async fn is_open(t: &TestHub, id: &str) -> bool {
    open_questions(t).await.iter().any(|item| item["id"] == id)
}

pub fn marker_exists(t: &TestHub) -> bool {
    t.home.path().join(".github/approval-marker").exists()
}

pub fn assert_last_permission(w: &Watcher, expected: &str) {
    let output = w.output();
    let permission = output.rsplit("permission=").next().unwrap_or_default();
    assert!(permission.starts_with(expected), "{output}");
}

pub async fn wait_for_permission(w: &mut Watcher, count: usize, expected: &str) {
    while w.output().matches("permission=").count() < count {
        w.turn_completed().await;
    }
    assert_last_permission(w, expected);
}

// Race any approval against the completion of this very turn. An unexpected
// answer from the policy is an assertion failure, not a timeout waiting for a question.
pub async fn permission_turn(
    t: &TestHub,
    w: &mut Watcher,
    id: AgentId,
    prompt: &str,
    question: Option<(&str, &str)>,
    expected: &str,
) {
    let start = w.seen.len();
    let message = send_turn(t, id, prompt).await;
    let question_or_completion = |e: &crossagents_core::Event| {
        matches!(&e.kind, EventKind::HumanAsked { item } if item.from == id)
            || matches!(e.kind, EventKind::AgentTurnCompleted { id: agent, message_id, .. }
                if agent == id && message_id == message)
    };
    let mut event = w.until(prompt, question_or_completion).await;
    if let Some((reason, title)) = question {
        let EventKind::HumanAsked { item } = event.kind else {
            panic!(
                "{prompt}: completed without required human approval: {}",
                w.output()
            );
        };
        assert_eq!(item.action, Some(HumanAction::Approval));
        assert!(item.text.contains(reason), "{}", item.text);
        assert!(item.text.contains(title), "{}", item.text);
        assert_eq!(item.options, vec!["允许".to_owned(), "拒绝".to_owned()]);
        assert_eq!(item.default.as_deref(), Some("拒绝"));
        t.post(
            &format!("/v1/questions/{}/answer", item.id),
            serde_json::json!({"answer":"拒绝"}),
        )
        .await
        .error_for_status()
        .unwrap();
        event = w
            .until("turn after human refusal", question_or_completion)
            .await;
    }
    assert!(
        matches!(
            event.kind,
            EventKind::AgentTurnCompleted {
                stop_reason: StopReason::EndTurn,
                ..
            }
        ),
        "{prompt}: expected turn completion, got {:?}",
        event.kind
    );
    let output: String = w.seen[start..]
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::AgentOutput {
                id: agent, text, ..
            } if *agent == id => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        output.contains(&format!("permission={expected} ")),
        "{prompt}: {output}"
    );
}
