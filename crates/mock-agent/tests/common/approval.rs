//! Real Codex guard, approval card, and durable receipt fixture.
use super::{TestHub, Watcher};
use crossagents_core::{Agent, AgentId, EventKind, HumanAction, HumanItem, MessageId, StopReason};
use serde_json::{Value, json};

pub async fn start() -> TestHub {
    TestHub::start_with(super::native::codex).await
}

pub async fn guarded(t: &TestHub, policy: Value) -> Agent {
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

pub async fn ask_marker(t: &TestHub, watcher: &mut Watcher, agent: &Agent) -> HumanItem {
    t.send(agent.id, "[tool-marker]").await;
    let event = watcher
        .until(
            "actual vendor request",
            |event| matches!(&event.kind, EventKind::HumanAsked { item } if item.from == agent.id),
        )
        .await;
    match event.kind {
        EventKind::HumanAsked { item } => item,
        _ => unreachable!(),
    }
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

pub async fn receipt(t: &TestHub, id: &str) -> crossagents_core::human::ApprovalRecord {
    t.hub
        .bus
        .store()
        .approval_for_card(id)
        .await
        .unwrap()
        .unwrap()
}

pub async fn is_open(t: &TestHub, id: &str) -> bool {
    t.get_json("/v1/questions").await["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["id"] == id)
}

pub fn marker_exists(t: &TestHub) -> bool {
    t.home.path().join(".github/approval-marker").exists()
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
    let sent = t.send(id, prompt).await;
    let message: MessageId = serde_json::from_value(sent["message_id"].clone()).unwrap();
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
