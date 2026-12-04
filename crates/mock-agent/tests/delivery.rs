//! Delivering a person's message: why it waits, retries that do not repeat, and "send
//! now" that promotes a waiting message in place.

mod common;

use common::{MOCK_AGENT, TestHub, Watcher};
use crossagents_api_types::{Agent, Event, EventKind, MessageId, QueuedReason};
use crossagents_core::{DeliveryState, DriverKind, MessageSource};
use crossagents_hub::HubConfig;
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};

/// Plugin `native`: the mock speaking Claude Code's stream-json through `claude-native`, a
/// driver that resumes a session in another directory (`move_cwd`), with extra arguments for
/// the mock (e.g. `--steer-merge`).
fn native_plugin_with(args: &[&str]) -> impl FnOnce(&mut HubConfig) + use<> {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    move |config: &mut HubConfig| {
        let mut command = vec![MOCK_AGENT.to_owned(), "stream-json".to_owned()];
        command.extend(args.clone());
        config.plugins.insert(
            "native".to_owned(),
            PluginConfig {
                driver: Some(DriverKind::ClaudeNative),
                native_command: command,
                models: vec!["mock-native".into()],
                ..PluginConfig::default()
            },
        );
    }
}

impl TestHub {
    /// A `native` agent (see [`native_plugin_with`]) living in `cwd`.
    async fn add_native(&self, name: &str, cwd: &std::path::Path) -> Agent {
        let resp = self
            .post(
                "/v1/agents",
                json!({
                    "name": name, "plugin": "native", "model": "mock-native",
                    "cwd": cwd.display().to_string(),
                }),
            )
            .await;
        assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
        resp.json().await.unwrap()
    }
}

impl Watcher {
    /// Waits for an `agent.output` whose text contains `needle`.
    async fn output_with(&mut self, needle: &str) -> Event {
        self.until(
            needle,
            |e| matches!(&e.kind, EventKind::AgentOutput { text, .. } if text.contains(needle)),
        )
        .await
    }
}

fn message_id(body: &Value) -> MessageId {
    body["message_id"].as_str().unwrap().parse().unwrap()
}

/// An ordinary queued send says why it waits too: a turn is running, or a person's message
/// is already ahead of it.
#[tokio::test]
async fn a_queued_send_says_what_it_waits_for() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Vera", None).await;
    let mut w = t.watch().await;

    t.send(&agent.id.to_string(), "first [slow]").await;
    w.output_with("working").await;

    let second = t.send(&agent.id.to_string(), "SECOND PEAR").await;
    assert_eq!(second["queued"], true, "{second}");
    assert_eq!(second["queued_reason"], "turn_running", "{second}");

    // A person's message is already waiting: the next one is behind it.
    let third = t.send(&agent.id.to_string(), "THIRD PLUM").await;
    assert_eq!(third["queued"], true, "{third}");
    assert_eq!(third["queued_reason"], "owner_queue_ahead", "{third}");
}

/// A steer into an active turn succeeds immediately, reaches the model, and appears once
/// in the transcript.
#[tokio::test]
async fn a_message_steers_into_the_running_turn() {
    let t = TestHub::start_with(native_plugin_with(&["--steer-merge"])).await;
    let agent = t.add_native("Nova", t.home.path()).await;
    let mut w = t.watch().await;

    let first = t.send(&agent.id.to_string(), "first [wait-steer]").await;
    let parent = message_id(&first);
    w.output_with("waiting").await;

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages", agent.id),
            json!({ "text": "STEER KIWI", "steer": true }),
        )
        .await;
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["steered"], true, "{body}");
    assert_eq!(body["queued"], false, "{body}");
    let id = message_id(&body);

    let accepted = w
        .until("steered", |e| {
            matches!(&e.kind, EventKind::AgentSteered { message_id, text, .. }
            if *message_id == id && text.contains("KIWI"))
    })
    .await;
    assert!(matches!(&accepted.kind, EventKind::AgentSteered {
        parent_message_id: Some(actual), from: Some(MessageSource::Human), ..
    } if *actual == parent));
    let read = w.find("steer read", |e| {
        matches!(&e.kind, EventKind::AgentSteerRead { message_id, .. } if *message_id == id)
    })
    .await;
    let completed = w.turn_completed().await;
    let persisted = t.events("").await;
    for event in [&accepted, &read, &completed] {
        assert_eq!(
            persisted.iter().find(|stored| stored.seq == event.seq),
            Some(event)
        );
    }
    assert!(
        matches!(completed.kind, EventKind::AgentTurnCompleted { message_id, .. }
        if message_id == parent)
    );
    assert!(!persisted.iter().any(|e| matches!(e.kind,
        EventKind::AgentInput { message_id, .. } | EventKind::AgentTurnStarted { message_id, .. }
        if message_id == id)));

    let output = w.output();
    assert!(output.contains("first") && output.contains("STEER KIWI"), "{output}");
    let transcript: Value = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await
        .json()
        .await
        .unwrap();
    let turns: Vec<&Value> = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "turn")
        .collect();
    assert_eq!(turns.len(), 1, "{transcript:#?}");
    let items = turns[0]["items"].as_array().unwrap();
    let steer = items
        .iter()
        .find(|item| item["type"] == "steer")
        .unwrap_or_else(|| panic!("no steer item in {items:#?}"));
    assert_eq!(steer["message_id"], json!(id));
    assert_eq!(steer["parent_message_id"], json!(parent));
    assert_eq!(steer["accepted_at"], json!(accepted.ts));
    assert_eq!(steer["read_at"], json!(read.ts));
    assert_eq!(steer["from"]["kind"], "human");
    assert_eq!(steer["seq"], accepted.seq);
}

/// A driver that cannot steer (ACP) queues a `steer: true` message behind the running
/// turn, and says why: `runtime_no_steer`, never a silent queue.
#[tokio::test]
async fn a_driver_without_steer_queues_with_its_reason() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Otto", None).await;
    let mut w = t.watch().await;

    t.send(&agent.id.to_string(), "first [slow]").await;
    w.output_with("working").await;

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages", agent.id),
            json!({ "text": "QUEUED PEAR", "steer": true }),
        )
        .await;
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["steered"], false, "{body}");
    assert_eq!(body["queued"], true, "{body}");
    assert_eq!(body["queued_reason"], "runtime_no_steer", "{body}");
    let id = message_id(&body);

    let input = w
        .until(
            "queued input",
            |e| matches!(&e.kind, EventKind::AgentInput { message_id: m, .. } if *m == id),
        )
        .await;
    let EventKind::AgentInput {
        queued,
        queued_reason,
        ..
    } = &input.kind
    else {
        unreachable!()
    };
    assert!(*queued, "{input:?}");
    assert_eq!(
        *queued_reason,
        Some(QueuedReason::RuntimeNoSteer),
        "{input:?}"
    );

    // It was not lost: it runs once the turn it could not join ends.
    let resp = t
        .post(&format!("/v1/agents/{}/cancel", agent.id), json!({}))
        .await;
    assert_eq!(resp.status(), 204, "{}", resp.text().await.unwrap());
    w.output_with("QUEUED PEAR").await;
    w.turn_completed().await;
    assert!(
        !w.seen
            .iter()
            .any(|e| matches!(&e.kind, EventKind::AgentSteered { .. })),
        "nothing was steered"
    );
}

/// A steer that arrives just after the running turn ended is queued for the next one
/// with `no_active_turn` — also not silently.
#[tokio::test]
async fn a_steer_after_the_turn_ended_says_no_active_turn() {
    let t = TestHub::start_with(native_plugin_with(&[])).await;
    let agent = t.add_native("Nell", t.home.path()).await;
    let mut w = t.watch().await;

    t.send(&agent.id.to_string(), "first").await;
    w.turn_completed().await;

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages", agent.id),
            json!({ "text": "NEXT PLUM", "steer": true }),
        )
        .await;
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["steered"], false, "{body}");
    assert_eq!(body["queued"], false, "{body}");
    assert_eq!(body["queued_reason"], "no_active_turn", "{body}");
    let id = message_id(&body);

    let input = w
        .until(
            "input",
            |e| matches!(&e.kind, EventKind::AgentInput { message_id: m, .. } if *m == id),
        )
        .await;
    let EventKind::AgentInput { queued_reason, .. } = &input.kind else {
        unreachable!()
    };
    assert_eq!(
        *queued_reason,
        Some(QueuedReason::NoActiveTurn),
        "{input:?}"
    );

    // It is the next turn, read by the model.
    w.output_with("NEXT PLUM").await;
    w.turn_completed().await;
}

/// A steer the CLI cannot take (its stdin is gone) is a visible failure: the response says
/// `steer_write_failed`, the event says it too, and nothing is queued — the person decides
/// whether to send it again.
#[tokio::test]
async fn a_failed_steer_write_is_shown_and_never_queued() {
    let t = TestHub::start_with(native_plugin_with(&["--stdin-stuck"])).await;
    let agent = t.add_native("Wade", t.home.path()).await;
    let mut w = t.watch().await;

    t.send(&agent.id.to_string(), "first [slow]").await;
    // The mock stopped reading its input when it took this message: the steer below
    // cannot be written into it.
    w.output_with("working").await;

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages", agent.id),
            json!({ "text": "STEER WREN", "steer": true }),
        )
        .await;
    assert_eq!(resp.status(), 502, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "agent_error", "{body}");
    assert_eq!(body["error"]["reason"], "steer_write_failed", "{body}");

    let refused = w
        .until("refused", |e| {
            matches!(&e.kind, EventKind::AgentInputRefused { text, .. } if text.contains("WREN"))
        })
        .await;
    let EventKind::AgentInputRefused {
        message_id: refused_id,
        reason,
        ..
    } = &refused.kind
    else {
        unreachable!()
    };
    assert_eq!(*reason, QueuedReason::SteerWriteFailed, "{refused:?}");
    // Not queued: no `agent.input` ever carried this message, so no turn can pick it up.
    assert!(
        !w.seen.iter().any(|e| matches!(
            &e.kind,
            EventKind::AgentInput { message_id: m, .. } if m == refused_id
        )),
        "the refused message was queued anyway"
    );

    // The CLI died with the write, so the hub says it exited and no `agent.input` for the
    // refused message ever existed. A new session carries on, and the refused text was
    // never read by a model.
    w.until("exited", |e| {
        matches!(&e.kind, EventKind::AgentExited { .. })
    })
    .await;
    t.send(&agent.id.to_string(), "after failure").await;
    w.output_with("after failure").await;
    assert!(!w.output().contains("WREN"), "{}", w.output());
}

/// The same `client_message_id` twice is one message: the second answer names the first
/// turn, and only one turn runs.
#[tokio::test]
async fn the_same_client_message_id_twice_is_one_message() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Dana", None).await;
    let mut w = t.watch().await;

    let client = MessageId::new();
    let path = format!("/v1/agents/{}/messages", agent.id);
    let body = json!({ "text": "ONCE FIG", "client_message_id": client });
    let (first, repeat, third) = tokio::join!(
        t.post(&path, body.clone()),
        t.post(&path, body.clone()),
        t.post(&path, body.clone())
    );
    assert_eq!(first.status(), 202, "{}", first.text().await.unwrap());
    assert_eq!(repeat.status(), 202, "{}", repeat.text().await.unwrap());
    let first: Value = first.json().await.unwrap();
    let repeat: Value = repeat.json().await.unwrap();
    assert_eq!(third.status(), 202, "{}", third.text().await.unwrap());
    let third: Value = third.json().await.unwrap();
    assert_eq!(message_id(&third), message_id(&first));
    assert_eq!(
        message_id(&repeat),
        message_id(&first),
        "a repeat is answered with the first message: {first} {repeat}"
    );
    assert_eq!(repeat["queued"], first["queued"], "{first} {repeat}");

    w.turn_completed().await;
    // One turn in the conversation, and the model read the words once.
    let transcript: Value = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        transcript["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "turn")
            .count(),
        1,
        "{transcript:#?}"
    );
    assert_eq!(w.output().matches("ONCE FIG").count(), 1, "{}", w.output());
}

/// A repeat that arrives after the message started still gets the first answer: it does
/// not open another turn.
#[tokio::test]
async fn a_repeat_after_it_started_is_the_first_message() {
    let t = TestHub::start_with(native_plugin_with(&[])).await;
    let agent = t.add_native("Rune", t.home.path()).await;
    let mut w = t.watch().await;

    let client = MessageId::new();
    let path = format!("/v1/agents/{}/messages", agent.id);
    let first: Value = t
        .post(
            &path,
            json!({ "text": "RUNNING FIG", "client_message_id": client }),
        )
        .await
        .json()
        .await
        .unwrap();
    let id = message_id(&first);
    w.output_with("RUNNING FIG").await;

    let repeat: Value = t
        .post(
            &path,
            json!({ "text": "RUNNING FIG", "client_message_id": client }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(message_id(&repeat), id, "{first} {repeat}");
    assert_eq!(repeat["queued"], first["queued"], "{first} {repeat}");

    w.turn_completed().await;
    let transcript: Value = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        transcript["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "turn")
            .count(),
        1,
        "{transcript:#?}"
    );
    assert_eq!(
        w.output().matches("RUNNING FIG").count(),
        1,
        "{}",
        w.output()
    );
}

/// `send-now` promotes the waiting message in place: the same id runs first, nothing is
/// withdrawn and sent again.
#[tokio::test]
async fn send_now_promotes_the_waiting_message_in_place() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Pia", None).await;
    let mut w = t.watch().await;

    t.send(&agent.id.to_string(), "first [slow]").await;
    w.output_with("working").await;
    let second = t.send(&agent.id.to_string(), "SECOND PEAR").await;
    let third = t.send(&agent.id.to_string(), "THIRD PLUM").await;
    let third_id = message_id(&third);

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages/{third_id}/send-now", agent.id),
            json!({}),
        )
        .await;
    assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        message_id(&body),
        third_id,
        "the promoted message keeps its id: {body}"
    );

    w.find("promotion changes the persisted waiting order", |e| {
        matches!(&e.kind, EventKind::AgentDeliveryChanged { id, pending: Some(pending), .. }
            if *id == agent.id && pending.as_slice() == [third_id, message_id(&second)])
    }).await;

    // The running turn is interrupted, and the promoted message is the next turn: it runs
    // before the one that was ahead of it.
    w.output_with("THIRD PLUM").await;
    w.output_with("SECOND PEAR").await;
    let output = w.output();
    assert!(
        output.find("THIRD PLUM") < output.find("SECOND PEAR"),
        "{output}"
    );
    assert_ne!(message_id(&second), third_id);

    // One turn, under the id it had while waiting.
    let transcript: Value = t
        .get(&format!("/v1/agents/{}/transcript", agent.id))
        .await
        .json()
        .await
        .unwrap();
    let promoted = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "turn")
        .find(|turn| turn["message_id"] == json!(third_id))
        .unwrap_or_else(|| panic!("no promoted turn in {transcript:#?}"));
    assert_eq!(promoted["message_id"], json!(third_id), "{promoted}");
    assert!(promoted["started_at"].is_string(), "{promoted}");
}

/// `send-now` on a message that already started is a conflict, and leaves the queue as it
/// was: the message waiting behind it still runs next.
#[tokio::test]
async fn send_now_on_a_started_message_is_a_conflict() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Ulf", None).await;
    let mut w = t.watch().await;

    let first = t.send(&agent.id.to_string(), "first [slow]").await;
    let first_id = message_id(&first);
    w.output_with("working").await;
    t.send(&agent.id.to_string(), "SECOND PEAR").await;

    let resp = t
        .post(
            &format!("/v1/agents/{}/messages/{first_id}/send-now", agent.id),
            json!({}),
        )
        .await;
    assert_eq!(resp.status(), 409, "{}", resp.text().await.unwrap());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "conflict", "{body}");
    assert_eq!(body["error"]["reason"], "already_started", "{body}");

    // The queue is untouched: the message sent before the attempt runs after the turn.
    let resp = t
        .post(&format!("/v1/agents/{}/cancel", agent.id), json!({}))
        .await;
    assert_eq!(resp.status(), 204, "{}", resp.text().await.unwrap());
    w.output_with("SECOND PEAR").await;
}

/// A stream rule without a steer-capable driver uses the same persisted admission and
/// starts under that exact identity, after interrupting the matched turn.
#[tokio::test]
async fn a_stream_rule_queues_under_its_original_message_id() {
    let t = TestHub::start().await;
    let rules = t.home.path().join(".crossagents/rules");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(rules.join("test.md"), "---\nmatch: working\n---\nRULE PEAR").unwrap();
    let agent = t.add_agent("Rules", None).await;
    let mut w = t.watch().await;
    let first = message_id(&t.send(agent.id, "first [slow]").await);
    let accepted = w
        .until("rule accepted", |e| {
            matches!(&e.kind,
        EventKind::AgentInput { text, from: Some(MessageSource::Notice), .. }
        if text.contains("RULE PEAR"))
        })
        .await;
    let EventKind::AgentInput {
        message_id,
        queued_reason,
        ..
    } = &accepted.kind
    else {
        unreachable!()
    };
    let rule = *message_id;
    assert_eq!(*queued_reason, Some(QueuedReason::RuntimeNoSteer));
    let ended = w
        .find("first completed", |e| {
            matches!(e.kind,
        EventKind::AgentTurnCompleted { message_id, .. } if message_id == first)
        })
        .await;
    let started = w
        .find("rule started", |e| {
            matches!(e.kind,
        EventKind::AgentTurnStarted { message_id, .. } if message_id == rule)
        })
        .await;
    let done = w
        .find("rule completed", |e| {
            matches!(e.kind,
        EventKind::AgentTurnCompleted { message_id, .. } if message_id == rule)
        })
        .await;
    assert!(accepted.seq < started.seq && ended.seq < started.seq && started.seq < done.seq);
    let events = t.events("").await;
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.kind,
        EventKind::AgentInput { message_id, .. } if message_id == rule))
            .count(),
        1
    );
    assert!(w.output().contains("RULE PEAR"));
}

/// A failed stream-rule steer is a refusal, never another queued message.
#[tokio::test]
async fn a_stream_rule_write_failure_does_not_requeue() {
    let t = TestHub::start_with(native_plugin_with(&["--stdin-stuck"])).await;
    let rules = t.home.path().join(".crossagents/rules");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(rules.join("test.md"), "---\nmatch: working\n---\nRULE WREN").unwrap();
    let agent = t.add_native("RulesFail", t.home.path()).await;
    let mut w = t.watch().await;
    t.send(agent.id, "first [slow]").await;
    let refused = w
        .find("rule refused", |e| {
            matches!(&e.kind,
        EventKind::AgentInputRefused { text, .. } if text.contains("RULE WREN"))
        })
        .await;
    assert!(matches!(
        &refused.kind,
        EventKind::AgentInputRefused {
            reason: QueuedReason::SteerWriteFailed,
            from: Some(MessageSource::Notice),
            ..
        }
    ));
    w.find("session exited", |e| {
        matches!(e.kind, EventKind::AgentExited { .. })
    })
    .await;
    let events = t.events("").await;
    assert!(!events.iter().any(|e| matches!(&e.kind,
        EventKind::AgentInput { text, .. } | EventKind::AgentSteered { text, .. }
        if text.contains("RULE WREN"))));
}

/// Pending decreases on execution start, not on completion. The final zero still has a
/// working turn. Compare live notifications with the actual SQLite-backed SSE replay.
#[tokio::test]
async fn twelve_waiting_messages_have_exact_pending_and_terminal_events() {
    let t = TestHub::start().await;
    let agent = t.add_agent("Queue", None).await;
    let mut w = t.watch().await;
    let first = message_id(&t.send(agent.id, "[slow] first").await);
    w.output_with("working").await;
    let mut ids = vec![first];
    for n in 1..=12 {
        let sent = t.send(agent.id, &format!("[slow] pending {n}")).await;
        assert_eq!(sent["queued"], true);
        ids.push(message_id(&sent));
        w.until("pending admission", |e| {
            matches!(&e.kind,
            EventKind::AgentDeliveryChanged { id, delivery, pending: Some(pending) }
            if *id == agent.id && delivery.state == DeliveryState::Turn && delivery.queued == n
                && pending.as_slice() == &ids[1..])
        })
        .await;
    }
    let transcript_path = format!("/v1/agents/{}/transcript?limit=2&slim=true", agent.id);
    let snapshot: Value = t.get(&transcript_path).await.json().await.unwrap();
    assert_eq!(snapshot["pending"], json!(&ids[1..]));
    assert_eq!(snapshot["messages"].as_array().unwrap().len(), 13);
    assert_eq!(snapshot["active_turn"]["message_id"], json!(first));
    let path = format!("/v1/agents/{}/cancel", agent.id);
    for (index, message) in ids.iter().enumerate() {
        assert_eq!(t.post(&path, json!({})).await.status(), 204);
        w.until("current turn ended", |e| {
            matches!(e.kind,
            EventKind::AgentTurnCompleted { message_id, .. } if message_id == *message)
        })
        .await;
        if let Some(next) = ids.get(index + 1) {
            w.until("next started", |e| {
                matches!(e.kind,
                EventKind::AgentTurnStarted { message_id, .. } if message_id == *next)
            })
            .await;
            w.until("next pending count", |e| {
                matches!(&e.kind,
                EventKind::AgentDeliveryChanged { id, delivery, pending: Some(pending) }
                if *id == agent.id && delivery.state == DeliveryState::Turn
                && delivery.queued == ids.len() - index - 2
                && pending.as_slice() == &ids[index + 2..])
            })
            .await;
            w.output_with("working").await;
            let snapshot: Value = t.get(&transcript_path).await.json().await.unwrap();
            assert_eq!(snapshot["pending"], json!(&ids[index + 2..]));
            assert_eq!(snapshot["delivery"]["state"], "turn");
            assert_eq!(snapshot["delivery"]["queued"], ids.len() - index - 2);
            let entries = snapshot["entries"].as_array().unwrap();
            assert_eq!(entries.last().unwrap()["message_id"], json!(next));
            assert_eq!(entries.last().unwrap()["kind"], "turn");
            assert!(snapshot["messages"].as_array().unwrap().iter().any(|m| m["message_id"] == json!(next)));
        }
    }
    w.until("fully idle", |e| {
        matches!(&e.kind,
        EventKind::AgentDeliveryChanged { id, delivery, pending: Some(pending) }
        if *id == agent.id && delivery.state == DeliveryState::Idle && delivery.queued == 0 && pending.is_empty())
    })
    .await;
    let replay = t.events("").await;
    let final_snapshot: Value = t.get(&format!("/v1/agents/{}/transcript", agent.id)).await.json().await.unwrap();
    assert_eq!(final_snapshot["pending"], json!([]));
    assert_eq!(final_snapshot["delivery"]["state"], "idle");
    assert!(final_snapshot["active_turn"].is_null());
    let entries = final_snapshot["entries"].as_array().unwrap();
    assert_eq!(entries.iter().filter(|e| e["kind"] == "receipt" || e["kind"] == "turn").count(), 26);
    assert!(entries.windows(2).all(|pair| pair[0]["seq"].as_u64() < pair[1]["seq"].as_u64()));
    let mut before = u64::MAX;
    let mut paged_entries = Vec::new();
    loop {
        let page: Value = t.get(&format!("/v1/agents/{}/transcript?limit=3&before={before}", agent.id))
            .await.json().await.unwrap();
        let page_entries = page["entries"].as_array().unwrap();
        if let Some(first) = page_entries.first() {
            before = first["seq"].as_u64().unwrap();
        }
        paged_entries.splice(0..0, page_entries.iter().cloned());
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(&paged_entries, entries);

    for message in ids {
        let events: Vec<_> = replay
            .iter()
            .filter(|e| {
                matches!(e.kind,
            EventKind::AgentInput { message_id, .. }
            | EventKind::AgentTurnStarted { message_id, .. }
            | EventKind::AgentTurnCompleted { message_id, .. } if message_id == message)
            })
            .collect();
        assert_eq!(events.len(), 3, "{events:?}");
        assert!(matches!(events[0].kind, EventKind::AgentInput { .. }));
        assert!(matches!(events[1].kind, EventKind::AgentTurnStarted { .. }));
        assert!(matches!(
            events[2].kind,
            EventKind::AgentTurnCompleted { .. }
        ));
        assert!(events.iter().all(|event| w.seen.contains(event)));
        let receipt = final_snapshot["messages"].as_array().unwrap().iter()
            .find(|r| r["message_id"] == json!(message)).unwrap();
        assert_eq!(receipt["accepted_seq"], events[0].seq);
        assert_eq!(receipt["accepted_at"], json!(events[0].ts));
        let turn = entries.iter().find(|e| e["kind"] == "turn" && e["message_id"] == json!(message)).unwrap();
        assert_eq!(turn["seq"], events[1].seq);
        assert_eq!(turn["started_at"], json!(events[1].ts));
        assert_eq!(turn["completed_at"], json!(events[2].ts));
    }
}

/// A peer message and a watch digest reach the same real inbox via the MCP and notice
/// paths. A tiny history page still contains both pending receipts and their true sources.
#[tokio::test]
async fn peer_and_notice_queue_members_are_independent_of_the_history_page() {
    let t = TestHub::start().await;
    let owner = t.add_team_agent("Owner", None).await;
    let peer = t.add_team_agent("Peer", None).await;
    t.hub.bus.store().insert_work(&crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: "Queue sources".into(),
        repo: owner.home.clone(),
        lead: owner.id,
        team: vec![peer.id],
        team_permission: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        archived_at: None,
    }).await.unwrap();
    let mut w = t.watch().await;
    t.send(owner.id, &format!(r#"[call watch {{"agent":"{}","on":["done"]}}]"#, peer.id)).await;
    w.until("watch installed", |e| matches!(e.kind,
        EventKind::AgentTurnCompleted { id, .. } if id == owner.id)).await;
    let running = message_id(&t.send(owner.id, "[slow]").await);
    w.until("owner executing", |e| matches!(e.kind,
        EventKind::AgentTurnStarted { message_id, .. } if message_id == running)).await;

    t.send(peer.id, &format!(r#"[call agent_send {{"to":"{}","text":"peer pending"}}]"#, owner.id)).await;
    let peer_input = w.find("peer receipt", |e| matches!(&e.kind,
        EventKind::AgentInput { id, from: Some(MessageSource::Agent { agent_id }), .. }
        if *id == owner.id && *agent_id == peer.id)).await;
    let EventKind::AgentInput { message_id: peer_id, .. } = peer_input.kind else { unreachable!() };
    let notice = w.find("watch digest receipt", |e| matches!(&e.kind,
        EventKind::AgentInput { id, from: Some(MessageSource::Notice), .. } if *id == owner.id)).await;
    let EventKind::AgentInput { message_id: notice_id, .. } = notice.kind else { unreachable!() };
    w.find("both queue members", |e| matches!(&e.kind,
        EventKind::AgentDeliveryChanged { id, pending: Some(pending), .. }
        if *id == owner.id && pending.as_slice() == [peer_id, notice_id])).await;
    let snapshot: Value = t.get(&format!("/v1/agents/{}/transcript?limit=1", owner.id))
        .await.json().await.unwrap();
    assert_eq!(snapshot["pending"], json!([peer_id, notice_id]));
    assert_eq!(snapshot["delivery"]["queued"], 2);
    assert_eq!(snapshot["active_turn"]["message_id"], json!(running));
    let receipts = snapshot["messages"].as_array().unwrap();
    let peer_receipt = receipts.iter().find(|r| r["message_id"] == json!(peer_id)).unwrap();
    assert_eq!(peer_receipt["from"], json!({"kind":"agent","agent_id":peer.id}));
    let notice_receipt = receipts.iter().find(|r| r["message_id"] == json!(notice_id)).unwrap();
    assert_eq!(notice_receipt["from"], json!({"kind":"notice"}));
    assert!(notice_receipt["input"].as_str().unwrap().contains("finished a turn"));
    assert_eq!(t.post(&format!("/v1/agents/{}/cancel", owner.id), json!({})).await.status(), 204);
}
