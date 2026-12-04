//! The persisted continuation reservation and the actual process inbox must agree when
//! the lead chooses to wait, including after Hub recovery.

mod common;

use chrono::{Duration, Utc};
use common::{TestHub, crossagents_bin, mock_plugins};
use common::continuation::{fixture, tool};
use crossagents_core::{
    CarriedNotice, EventKind, MessageId, MessageSource, NoticeClass, PendingNotice, Store,
};
use crossagents_hub::HubConfig;
use crossagents_store_sqlite::SqliteStore;
use serde_json::json;

/// Each case uses a real slow fixture turn to hold a durable wake in the inbox. In the
/// final case a human message takes over its notices before the lead chooses to wait.
#[tokio::test]
async fn wait_revokes_queued_continuation_with_or_without_a_human_carrier() {
    for (carried_by_person, other_class) in [
        (false, NoticeClass::Decide),
        (false, NoticeClass::Silent),
        (true, NoticeClass::Decide),
    ] {
        let t = TestHub::start().await;
        let (run, old) = fixture(&t).await;
        let store = t.hub.bus.store();
        let mut w = t.watch().await;
        let running = t.send_id(run.planner, "[slow]").await;
        w.until("running fixture", common::started(running))
        .await;
        // Model the process dying after a reservation and pending row were written, but
        // before it could be delivered. The real Hub then picks up that SQLite row.
        store.upsert_pending_notice(&old).await.unwrap();
        let other = PendingNotice {
            topic: "unrelated:discussion".into(),
            line: "UNRELATED NOTICE".into(),
            class: other_class,
            ..old.clone()
        };
        store.upsert_pending_notice(&other).await.unwrap();
        let replacement = PendingNotice {
            updated_at: other.updated_at + Duration::milliseconds(1),
            ..other.clone()
        };
        store.upsert_pending_notice(&replacement).await.unwrap();
        // A stale invalidation racing the replacement must leave the new row alone.
        store.delete_pending_notice(&other).await.unwrap();
        assert!(
            store
                .list_pending_notices(Some(run.planner))
                .await
                .unwrap()
                .iter()
                .any(|row| row.topic == replacement.topic
                    && row.updated_at == replacement.updated_at)
        );
        let wake = common::continuation::wait_carrier(&mut w, run.planner, &old.topic, "durable wake queued").await;
        w.until("wake in the actual pending queue", |e| {
            matches!(&e.kind,
            EventKind::AgentDeliveryChanged { id, pending: Some(pending), .. }
            if *id == run.planner && pending.contains(&wake))
        })
        .await;
        let discussion = if carried_by_person {
            Some(t.send_id(run.planner, "ordinary discussion").await)
        } else {
            None
        };
        tool(
            &t,
            &run,
            "run_wait",
            json!({"reason": "Wait for the person's direction"}),
        )
        .await;
        assert!(store.get_run(run.id).await.unwrap().is_waiting_for_user());
        let pending = store.list_pending_notices(Some(run.planner)).await.unwrap();
        assert!(pending.iter().all(|row| row.topic != old.topic));
        if other_class == NoticeClass::Silent {
            let silent = pending.iter().find(|row| row.topic == other.topic).unwrap();
            assert!(silent.carried_by.is_none());
            assert_eq!(silent.wake_tries, 0);
        }
        assert!(
            !t.events("").await.iter().any(common::completed(running)),
            "waiting interrupted a turn which had already started"
        );
        t.cancel(run.planner).await;
        let discussion = match discussion {
            Some(id) => id,
            None => t.send_id(run.planner, "ordinary discussion").await,
        };
        w.until("ordinary discussion completed", common::completed(discussion))
        .await;
        let events = t.events("").await;
        let output = common::transcript::agent_output(&events, run.planner);
        assert!(output.contains("ordinary discussion"), "{output}");
        assert!(output.contains("UNRELATED NOTICE"), "{output}");
        assert!(!output.contains("OLD AUTOMATIC CONTINUATION"), "{output}");
        assert_eq!(
            store
                .get_run(run.id)
                .await
                .unwrap()
                .continuation
                .unwrap()
                .attempts,
            1
        );
        if carried_by_person || other_class == NoticeClass::Silent {
            assert!(!events.iter().any(|event| matches!(event.kind,
                EventKind::AgentTurnStarted { id, message_id }
                if id == run.planner && message_id != running && message_id != discussion)));
        }
    }
}

#[tokio::test]
async fn waiting_keeps_a_claimed_continuation_running_but_retires_its_failed_wake() {
    let t = TestHub::start().await;
    let (run, mut old) = fixture(&t).await;
    old.line.push_str(" [slow]");
    let store = t.hub.bus.store();
    let mut w = t.watch().await;
    store.upsert_pending_notice(&old).await.unwrap();
    let running = common::continuation::wait_carrier(&mut w, run.planner, &old.topic, "durable continuation receipt").await;
    w.until("continuation already executing", common::started(running))
    .await;
    w.until("fixture in the slow turn", |e| {
        matches!(&e.kind,
        EventKind::AgentOutput { id, text, .. } if *id == run.planner && text.contains("working"))
    })
    .await;
    tool(
        &t,
        &run,
        "run_wait",
        json!({"reason": "Wait while this turn finishes"}),
    )
    .await;
    assert!(store.get_run(run.id).await.unwrap().is_waiting_for_user());
    assert!(!t.events("").await.iter().any(common::completed(running)));
    // If the already-claimed turn subsequently fails to finish, the canceled intent
    // must stay invalid rather than returning to the pending wake pool.
    t.cancel(run.planner).await;
    w.until("claimed wake interrupted by the person", common::completed(running))
    .await;
    let discussion = t.send_id(run.planner, "ordinary follow-up").await;
    w.until("human follow-up completed", common::completed(discussion))
    .await;
    assert!(
        store
            .list_pending_notices(Some(run.planner))
            .await
            .unwrap()
            .iter()
            .all(|row| row.topic != old.topic)
    );
    assert!(!t.events("").await.iter().any(|e| matches!(e.kind,
        EventKind::AgentTurnStarted { id, message_id }
        if id == run.planner && message_id != running && message_id != discussion)));
    assert!(w.output().contains("ordinary follow-up"));
}

#[tokio::test]
async fn restart_reconciles_wait_and_preserves_the_breaker_until_explicit_reset() {
    let mut t = TestHub::start().await;
    let (run, old) = fixture(&t).await;
    tool(&t, &run, "run_wait", json!({"reason": "Discussion"})).await;
    let store = t.hub.bus.store();
    let mut parked = store.get_run(run.id).await.unwrap();
    let state = parked.continuation.as_mut().unwrap();
    state.health.pause(Utc::now(), "test breaker".into());
    let health = state.health.clone();
    store.update_run(&parked).await.unwrap();
    let path = format!("/v1/runs/{}/policy", run.id);
    for enabled in [false, true] {
        t.post(
            &path,
            json!({"continuation": {"enabled": enabled, "interval_seconds": 3600}}),
        )
        .await
        .error_for_status()
        .unwrap();
        let state = store.get_run(run.id).await.unwrap().continuation.unwrap();
        assert!(state.is_waiting_for_user());
        assert_eq!(state.health, health);
    }
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    // Reproduce a crash window: the wait decision is durable, but a prior version was
    // still present when the old Hub died. Recovery must not present it to the fixture.
    // Shutdown closes the Hub's pool, so write the crash state through a fresh connection.
    let offline_store = SqliteStore::open(&t.paths.db()).await.unwrap();
    offline_store.upsert_pending_notice(&old).await.unwrap();
    // An accepted digest whose withdrawal event was lost must also be recognized even
    // if its original carrier row no longer identifies that message.
    let orphan = MessageId::new();
    offline_store
        .append_event(EventKind::NoticeCarried {
            id: run.planner,
            message_id: orphan,
            notices: vec![CarriedNotice {
                topic: old.topic.clone(),
                line: old.line.clone(),
                class: old.class,
            }],
        })
        .await
        .unwrap();
    offline_store
        .append_event(EventKind::AgentInput {
            id: run.planner,
            message_id: orphan,
            text: old.line.clone(),
            queued: true,
            from: Some(MessageSource::Notice),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        })
        .await
        .unwrap();
    // Preserve an unrelated silent notice already owned by a waiting human receipt.
    let recovered_person = MessageId::new();
    let other = PendingNotice {
        topic: "unrelated:restart".into(),
        line: "PERSISTED ORDINARY NOTICE".into(),
        class: NoticeClass::Silent,
        ..old.clone()
    };
    offline_store.upsert_pending_notice(&other).await.unwrap();
    offline_store
        .append_event(EventKind::AgentInput {
            id: run.planner,
            message_id: recovered_person,
            text: "persisted human discussion".into(),
            queued: true,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: vec![other.line.clone()],
            queued_reason: None,
        })
        .await
        .unwrap();
    offline_store
        .mark_notices_carried(
            run.planner,
            &[(other.topic.clone(), other.updated_at)],
            recovered_person,
        )
        .await
        .unwrap();
    offline_store.close().await;
    drop(offline_store);
    let mut config = HubConfig::new(t.paths.clone(), 0);
    config.plugins = mock_plugins();
    config.mcp_command = Some(vec![crossagents_bin().display().to_string(), "mcp".into()]);
    t.hub = crossagents_hub::start(config).await.unwrap();
    t.base = format!("http://{}", t.hub.addr);
    let mut w = t.watch().await;
    let discussion = t.send_id(run.planner, "ordinary discussion after restart").await;
    w.until("discussion after restart completed", common::completed(discussion))
    .await;
    let recovered_events = tokio::time::timeout(common::wait_limit(), async {
        loop {
            let events = t.events("").await;
            if events.iter().any(common::completed(recovered_person)) && t.agent(run.planner).await.status == crossagents_core::AgentStatus::Idle
            {
                break events;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the recovered human receipt completed");
    assert!(recovered_events.iter().any(|e| matches!(e.kind,
        EventKind::AgentInputWithdrawn { message_id, .. } if message_id == orphan)));
    assert!(!recovered_events.iter().any(common::started(orphan)));
    let output = common::transcript::agent_output(&recovered_events, run.planner);
    assert!(output.contains("persisted human discussion"), "{output}");
    assert!(output.contains("PERSISTED ORDINARY NOTICE"), "{output}");
    let store = t.hub.bus.store();
    let state = store.get_run(run.id).await.unwrap().continuation.unwrap();
    assert!(state.is_waiting_for_user());
    assert_eq!(state.health, health);
    assert!(
        store
            .list_pending_notices(Some(run.planner))
            .await
            .unwrap()
            .iter()
            .all(|row| row.topic != old.topic)
    );
    assert!(
        !t.events("").await.iter().any(|event| matches!(&event.kind,
        EventKind::AgentOutput { id, text, .. } if *id == run.planner && text.contains(&old.line)))
    );
    tool(&t, &run, "run_resume", json!({})).await;
    assert!(
        store
            .get_run(run.id)
            .await
            .unwrap()
            .continuation
            .unwrap()
            .health
            .is_paused()
    );
    for enabled in [false, true] {
        t.post(
            &path,
            json!({"continuation": {"enabled": enabled, "interval_seconds": 3600}}),
        )
        .await
        .error_for_status()
        .unwrap();
        let state = store.get_run(run.id).await.unwrap().continuation.unwrap();
        assert_eq!(state.health, health);
    }
    t.post(&path, json!({"reset_attempts": true}))
        .await
        .error_for_status()
        .unwrap();
    t.hub.orchestrator.continue_runs().await;
    let mut resumed = store.get_run(run.id).await.unwrap();
    let state = resumed.continuation.as_mut().unwrap();
    assert_eq!(state.attempts, 0);
    assert_eq!(state.health, Default::default());
    state.next_at = Some(Utc::now() - Duration::seconds(1));
    store.update_run(&resumed).await.unwrap();
    t.hub.orchestrator.continue_runs().await;
    let receipt = w.until("new reservation delivered", |event| matches!(&event.kind,
        EventKind::NoticeCarried { id, notices, .. }
        if *id == run.planner && notices.iter().any(|n| n.topic == old.topic && n.line.contains("Run continuation 1/3")))).await;
    let EventKind::NoticeCarried {
        message_id: fresh, ..
    } = receipt.kind
    else {
        unreachable!()
    };
    w.until("new continuation fixture completed", common::completed(fresh))
    .await;
    assert!(w.output().contains("Run continuation 1/3"));
    let state = store.get_run(run.id).await.unwrap().continuation.unwrap();
    assert_eq!(state.attempts, 1);
    assert_eq!(state.health.runs.len(), 1);
    assert!(state.health.runs[0].ok);
}
