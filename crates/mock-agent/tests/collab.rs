//! H1-1: identity, threads, retries, reminders, watches and the
//! notification digest, driven through the mock agent's `[call …]` directives.

mod common;

use common::TestHub;
use crossagents_core::{EventKind, MessageSource};

fn input_of(event: &crossagents_core::Event) -> Option<(&str, &MessageSource)> {
    match &event.kind {
        EventKind::AgentInput {
            text,
            from: Some(from),
            ..
        } => Some((text.as_str(), from)),
        _ => None,
    }
}

async fn group(t: &TestHub, lead: &crossagents_core::Agent, team: Vec<crossagents_core::AgentId>) {
    t.hub.bus.store().insert_work(&crossagents_core::Work {
        id: crossagents_core::WorkId::new(),
        title: "Collaboration".into(),
        repo: lead.home.clone(),
        lead: lead.id,
        team,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        archived_at: None,
    }).await.unwrap();
}

#[tokio::test]
async fn whoami_lists_groups_and_tools() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    group(&t, &alice, vec![]).await;
    let mut w = t.watch().await;
    t.send(alice.id, "[call whoami {}]").await;
    w.find("turn completed", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let out = w.output();
    // A plain chat outside any run: no role's group, no run tools.
    assert!(
        out.contains(r#""everyone""#) && !out.contains(r#""conversation""#),
        "{out}"
    );
    assert!(!out.contains(r#""assignee""#), "{out}");
    assert!(
        out.contains("remind_set") && !out.contains("work_start") && !out.contains("agent_spawn"),
        "{out}"
    );
    for run_tool in [
        "plan_submit",
        "task_complete",
        "task_create",
        "workspace_run",
    ] {
        assert!(!out.contains(run_tool), "{run_tool}: {out}");
    }
}

#[tokio::test]
async fn replies_join_the_thread_and_retries_send_once() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"ping, are you there?"}}]"#, bob.id),
    )
    .await;
    let ping = w
        .until("bob gets ping", |e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("ping"))
        })
        .await;
    let EventKind::AgentInput {
        message_id: ping_id,
        from,
        thread,
        ..
    } = ping.kind
    else {
        unreachable!()
    };
    assert_eq!(from, Some(MessageSource::Agent { agent_id: alice.id }));
    assert_eq!(thread, None);

    // A retried send within the minute is the same message.
    w.find("alice done", |e| {
        e.kind.agent_id() == Some(alice.id)
            && matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"ping, are you there?"}}]"#, bob.id),
    )
    .await;
    w.until("alice done again", |e| {
        e.kind.agent_id() == Some(alice.id)
            && matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    assert!(w.output().contains(r#""repeated": true"#), "{}", w.output());

    // Bob answers; Alice's input joins the thread and quotes what it answers.
    let reply = format!(
        r#"[call agent_send {{"to":"{}","text":"pong","reply_to":"{ping_id}"}}]"#,
        alice.id
    );
    t.send(bob.id, &reply).await;
    let pong = w
        .until("alice gets pong", |e| {
            e.kind.agent_id() == Some(alice.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("pong"))
        })
        .await;
    let EventKind::AgentInput {
        reply_to,
        thread,
        reply_excerpt,
        ..
    } = pong.kind
    else {
        unreachable!()
    };
    assert_eq!(reply_to, Some(ping_id));
    assert_eq!(thread, Some(ping_id));
    assert_eq!(reply_excerpt.as_deref(), Some("ping, are you there?"));
    let pings = w
        .seen
        .iter()
        .filter(|e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(t, _)| t.contains("ping"))
        })
        .count();
    assert_eq!(pings, 1, "the retried ping was delivered again");
}

#[tokio::test]
async fn reminders_and_watches_arrive_as_one_digest() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    // A reminder comes due and arrives as a notice.
    t.send(
        alice.id,
        &format!(
            r#"[call remind_set {{"after_minutes":0.02,"note":"check the build"}}] [call watch {{"agent":"{}","on":["done"]}}]"#,
            bob.id
        ),
    )
    .await;
    w.find("reminder fired", |e| {
        matches!(e.kind, EventKind::ReminderFired { .. })
    })
    .await;
    w.find("notice to alice", |e| {
        e.kind.agent_id() == Some(alice.id)
            && input_of(e).is_some_and(|(text, from)| {
                *from == MessageSource::Notice && text.contains("check the build")
            })
    })
    .await;

    // While Alice is busy, news about Bob gathers in one waiting digest.
    w.until(
        "alice read the notice",
        |e| matches!(e.kind, EventKind::AgentTurnCompleted { id, .. } if id == alice.id),
    )
    .await;
    t.send(alice.id, "[slow]").await;
    w.until(
        "alice busy",
        |e| matches!(e.kind, EventKind::AgentTurnStarted { id, .. } if id == alice.id),
    )
    .await;
    t.send(bob.id, "one").await;
    w.until("first notice queued", |e| {
        e.kind.agent_id() == Some(alice.id)
            && input_of(e).is_some_and(|(text, from)| {
                *from == MessageSource::Notice && text.contains("bob finished a turn")
            })
    })
    .await;
    t.send(bob.id, "two").await;
    w.until(
        "digest updated",
        |e| matches!(e.kind, EventKind::AgentInputUpdated { id, .. } if id == alice.id),
    )
    .await;
    let queued_notices = w
        .seen
        .iter()
        .filter(|e| {
            e.kind.agent_id() == Some(alice.id)
                && input_of(e).is_some_and(|(text, from)| {
                    *from == MessageSource::Notice && text.contains("bob")
                })
        })
        .count();
    assert_eq!(queued_notices, 1, "notices piled up instead of merging");
    t.post(&format!("/v1/agents/{}/cancel", alice.id), serde_json::json!({}))
        .await;
}

/// The text of `event` when it is a message for `to` that the hub forwarded from `from`.
fn forwarded_to(
    event: &crossagents_core::Event,
    to: crossagents_core::AgentId,
    from: crossagents_core::AgentId,
) -> bool {
    event.kind.agent_id() == Some(to)
        && input_of(event).is_some_and(|(text, source)| {
            text.contains("forwarded by the hub")
                && *source == MessageSource::Agent { agent_id: from }
        })
}

#[tokio::test]
async fn an_answer_only_written_reaches_the_teammate_who_asked() {
    let t = TestHub::start().await;
    let alice = t.add_team_agent("alice", None).await;
    let bob = t.add_team_agent("bob", None).await;
    group(&t, &alice, vec![bob.id]).await;
    let mut w = t.watch().await;

    // Bob (the mock) answers in text only: its echo of the question.
    t.send(
        alice.id,
        &format!(r#"[call agent_send {{"to":"{}","text":"what did the tests say?"}}]"#, bob.id),
    )
    .await;
    let ask = w
        .until("bob gets the question", |e| {
            e.kind.agent_id() == Some(bob.id)
                && input_of(e).is_some_and(|(text, _)| text.contains("what did the tests say?"))
        })
        .await;
    let EventKind::AgentInput {
        message_id: ask_id,
        text,
        ..
    } = ask.kind
    else {
        unreachable!()
    };
    // The header names the message, so it can be answered with reply_to alone.
    assert!(
        text.starts_with(&format!("Message from alice (id {ask_id}):")),
        "{text}"
    );

    let answer = w
        .until("alice gets bob's answer", |e| {
            forwarded_to(e, alice.id, bob.id)
        })
        .await;
    let EventKind::AgentInput {
        message_id: answer_id,
        text,
        reply_to,
        ..
    } = answer.kind
    else {
        unreachable!()
    };
    assert_eq!(reply_to, Some(ask_id));
    assert!(
        text.contains("what did the tests say?"),
        "the answer is bob's turn text: {text}"
    );

    // Alice's own text answer to the forwarded one stays with her: nothing bounces back.
    w.until("alice answered the forward", |e| {
        matches!(&e.kind, EventKind::AgentTurnCompleted { id, message_id, .. } if *id == alice.id && *message_id == answer_id)
    })
    .await;
    // A forward would be on its way by now; a person's message to bob goes in after it.
    let sent = t.send(bob.id, "a person's message").await;
    let settled: crossagents_core::MessageId =
        serde_json::from_value(sent["message_id"].clone()).unwrap();
    w.until("bob takes the person's message", |e| {
        matches!(&e.kind, EventKind::AgentTurnCompleted { id, message_id, .. } if *id == bob.id && *message_id == settled)
    })
    .await;
    let to_bob = w
        .seen
        .iter()
        .filter(|e| forwarded_to(e, bob.id, alice.id))
        .count();
    assert_eq!(
        to_bob, 0,
        "an answer to a forwarded answer was forwarded again"
    );
    // Nor is a person's message answered back to anyone.
    let to_alice = w
        .seen
        .iter()
        .filter(|e| forwarded_to(e, alice.id, bob.id))
        .count();
    assert_eq!(to_alice, 1, "{to_alice} forwards to alice");
}
