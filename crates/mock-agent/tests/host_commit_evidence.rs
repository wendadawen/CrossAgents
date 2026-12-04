//! Real Hub, native Codex fixture, runtime-host TCP replay and temporary SQLite.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{TestHub, wait_limit};
use common::host::{hosted_hub, stop_hosted_hub, wait_persisted_turn, leave_during_turn, peer, release_fixture, receipt, offline_delta};
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceiptKind,
};
use crossagents_core::{
    Agent, EventBus, EventKind, MessageId, OutputStream, StopReason,
};
use crossagents_store_sqlite::SqliteStore;
use serde_json::json;
use tokio::io::AsyncWriteExt;

// Runtime-host settings are process-wide in the Hub/driver library.
static HOST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn add(t: &TestHub, name: &str) -> Agent {
    t.post("/v1/agents", json!({"name":name,"plugin":"codex","model":"mock-codex","cwd":t.home.path(),"config":{"permission":"bypass"}}))
        .await.error_for_status().unwrap().json().await.unwrap()
}

async fn wait_turn(t: &TestHub, turn: MessageId) {
    let event = wait_persisted_turn(t, turn).await;
    assert!(matches!(event.kind, EventKind::AgentTurnCompleted { stop_reason: StopReason::EndTurn, .. }));
}

#[tokio::test]
async fn unacknowledged_cursor_does_not_duplicate_a_durable_delta_and_lost_range_is_unknown() {
    let _serial = HOST_SERIAL.lock().await;
    let t = hosted_hub(tempfile::tempdir().unwrap(), false).await;
    let agent = add(&t, "fixture").await;
    let db = t.paths.db();
    let offline = leave_during_turn(t, &agent, "[wait-steer] duplicate-source-cursor").await;
    let source = common::host::source(&offline.record);
    let store = Arc::new(SqliteStore::open(&db).await.unwrap());
    let previous = store.frontier(&source).await.unwrap();
    assert!(
        previous > 0,
        "real native host must use the SQLite receipt journal"
    );
    let (mut socket, _) = peer(&offline.record).await;
    release_fixture(&mut socket, &offline).await;
    let (seq, delta) = offline_delta(&mut socket, previous).await;
    // Reproduce the state after a process crash between durable receipt + EventBus
    // delta and transport ACK. The fixture's actual wire frame is still retained.
    for n in previous + 1..=seq {
        assert_eq!(
            store
                .commit(&receipt(&source, n, n, HostReceiptKind::DeliveryUnknown))
                .await
                .unwrap(),
            HostCommit::Recorded
        );
    }
    let bus = EventBus::new(store.clone());
    bus.publish(EventKind::AgentOutput {
        id: agent.id,
        stream: OutputStream::Text,
        text: delta.clone(),
    })
    .await
    .unwrap();
    drop(socket); // no ACK, so the next native client's replay contains the same source cursor
    drop(bus);
    store.close().await;
    let t = hosted_hub(offline.home, false).await;
    wait_turn(&t, offline.message).await;
    let output: String = t
        .events("")
        .await
        .iter()
        .filter(|event| event.seq > offline.before)
        .filter_map(|event| match &event.kind {
            EventKind::AgentOutput {
                id,
                stream: OutputStream::Text,
                text,
            } if *id == agent.id => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        output.matches(&delta).count(),
        1,
        "source cursor replay duplicated output: {output}"
    );
    assert!(
        output.contains("duplicate-source-cursor"),
        "remaining live replay was lost: {output}"
    );
    assert_eq!(
        source,
        common::host::source(
            &crossagents_drivers::host::records(&t.paths.runtimes())
                .pop()
                .unwrap()
        )
    );
    let saved = SqliteStore::open(&db).await.unwrap();
    assert!(
        saved
            .host_suppressed_replays(&source)
            .await
            .unwrap()
            .contains(&HostCursor {
                source: source.clone(),
                seq
            }),
        "suppressed source cursor must have explicit durable unknown evidence"
    );
    saved.close().await;

    let offline = leave_during_turn(t, &agent, "[wait-steer] lost-source-cursor").await;
    let store = SqliteStore::open(&db).await.unwrap();
    let previous = store.frontier(&source).await.unwrap();
    let (mut socket, _) = peer(&offline.record).await;
    release_fixture(&mut socket, &offline).await;
    let (lost, _) = offline_delta(&mut socket, previous).await;
    // Simulate a previously acknowledged range for which the current durable
    // journal has no evidence. This must be visible as uncertainty on adoption.
    let ack = json!({"t":"ack","seq":lost,"evidence":"durable_unknown"});
    tokio::time::timeout(wait_limit(), async {
        loop {
            socket
                .get_mut()
                .write_all(format!("{ack}\n").as_bytes())
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(socket);
            let (next, hello) = peer(&offline.record).await;
            if hello["replay"]["acknowledged"].as_u64().unwrap() >= lost {
                drop(next);
                break;
            }
            socket = next;
        }
    })
    .await
    .expect("host must accept the simulated prior ACK before adoption");
    store.close().await;
    let t = hosted_hub(offline.home, false).await;
    wait_turn(&t, offline.message).await;
    let reopened = SqliteStore::open(&db).await.unwrap();
    let saved = reopened.host_delivery_receipts(&source).await.unwrap();
    assert!(
        saved
            .iter()
            .any(|r| r.kind == HostReceiptKind::PriorAckUnknown
                && r.first <= lost
                && r.last >= lost),
        "missing acknowledged range was not persisted as unknown: {saved:?}"
    );
    assert!(
        saved
            .windows(2)
            .all(|pair| pair[0].last + 1 == pair[1].first)
    );
    reopened.close().await;
    let home = stop_hosted_hub(t).await;

    // The reopened logical session has a new physical source and starts at its own cursor.
    let t = hosted_hub(home, false).await;
    let sent = t.send(agent.id, "fresh physical host").await;
    let turn = serde_json::from_value(sent["message_id"].clone()).unwrap();
    wait_turn(&t, turn).await;
    let record = crossagents_drivers::host::records(&t.paths.runtimes())
        .pop()
        .unwrap();
    let new_source = common::host::source(&record);
    assert_ne!(new_source, source);
    let reopened = SqliteStore::open(&db).await.unwrap();
    let new_receipts = reopened.host_delivery_receipts(&new_source).await.unwrap();
    assert_eq!(new_receipts.first().unwrap().first, 1);
    assert!(new_receipts.iter().all(|r| r.source == new_source));
    assert!(
        reopened
            .host_delivery_receipts(&source)
            .await
            .unwrap()
            .len()
            >= saved.len()
    );
    reopened.close().await;
    stop_hosted_hub(t).await;
}
