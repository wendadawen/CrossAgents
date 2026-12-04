//! Real Hub, native Codex fixture, runtime-host TCP replay and temporary SQLite.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{MOCK_AGENT, TestHub, crossagents_bin, hub_permit, mock_plugins, wait_limit};
use crossagents_core::driver::host_delivery::{
    HostCommit, HostCommitJournal, HostCursor, HostReceipt, HostReceiptKind, HostSource,
    HostUnknownBoundary, HostUnknownBoundaryKind,
};
use crossagents_core::{
    Agent, CoreError, DriverKind, EventBus, EventKind, MessageId, OutputStream, StopReason,
};
use crossagents_drivers::host::{self, HostRecord};
use crossagents_drivers::launch::{LaunchSpec, launch};
use crossagents_hub::{HubConfig, Paths};
use crossagents_plugins::PluginConfig;
use crossagents_store_sqlite::SqliteStore;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

// Runtime-host settings are process-wide in the Hub/driver library.
static HOST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

async fn add(t: &TestHub, name: &str) -> Agent {
    t.post("/v1/agents", json!({"name":name,"plugin":"codex","model":"mock-codex","cwd":t.home.path(),"config":{"permission":"bypass"}}))
        .await.error_for_status().unwrap().json().await.unwrap()
}

struct OfflineTurn {
    home: tempfile::TempDir,
    record: HostRecord,
    message: MessageId,
    before: u64,
    thread: String,
    vendor_turn: String,
}

async fn leave_during_turn(t: TestHub, agent: &Agent, prompt: &str) -> OfflineTurn {
    let before = t.hub.bus.store().latest_event_seq().await.unwrap();
    let mut watch = t.watch().await;
    let sent = t.send(agent.id, prompt).await;
    let message = serde_json::from_value(sent["message_id"].clone()).unwrap();
    watch.until("native fixture waiting", |event| matches!(&event.kind, EventKind::AgentOutput { id, text, .. } if *id == agent.id && text.contains("waiting "))).await;
    drop(watch);
    let events = t.events("").await;
    let thread = events
        .iter()
        .rev()
        .find_map(|event| match &event.kind {
            EventKind::AgentSessionStarted { id, session_id } if *id == agent.id => {
                Some(session_id.clone())
            }
            _ => None,
        })
        .expect("native thread identity");
    let vendor_turn = events
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::AgentToolTurn {
                message_id,
                vendor_turn_id: Some(id),
                ..
            } if *message_id == message => Some(id.clone()),
            _ => None,
        })
        .expect("native turn identity");
    let record = host::records(&t.paths.runtimes())
        .pop()
        .expect("native host must be present");
    t.hub.shutdown();
    t.hub.wait().await.unwrap();
    OfflineTurn {
        home: t.home,
        record,
        message,
        before,
        thread,
        vendor_turn,
    }
}

// The fixture blocks until steered. Release it while the Hub is disconnected, so the
// fault window does not depend on the speed of the CI machine or a sleep duration.
async fn release_fixture(socket: &mut BufReader<TcpStream>, turn: &OfflineTurn) {
    let request = json!({"jsonrpc":"2.0","id":999,"method":"turn/steer","params":{
        "threadId":turn.thread,"expectedTurnId":turn.vendor_turn,"input":[{"type":"text","text":"resume-fixture"}]
    }});
    let input = json!({"t":"in","line":request.to_string()});
    socket
        .get_mut()
        .write_all(format!("{input}\n").as_bytes())
        .await
        .unwrap();
}

async fn peer(record: &HostRecord) -> (BufReader<TcpStream>, Value) {
    let mut socket = TcpStream::connect(("127.0.0.1", record.port))
        .await
        .unwrap();
    let hello = json!({"t":"hello","id":record.id,"token":record.token});
    socket
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .unwrap();
    let mut socket = BufReader::new(socket);
    let response = frame(&mut socket).await;
    assert_eq!(response["t"], "hello");
    assert!(response["replay"].is_object());
    (socket, response)
}

async fn frame(socket: &mut BufReader<TcpStream>) -> Value {
    let mut line = String::new();
    let n = tokio::time::timeout(wait_limit(), socket.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(n, 0, "host went away before observation");
    serde_json::from_str(&line).unwrap()
}

fn source(record: &HostRecord) -> HostSource {
    HostSource {
        id: record.id.clone(),
        started_at: record.started_at,
    }
}

fn receipt(source: &HostSource, first: u64, last: u64, kind: HostReceiptKind) -> HostReceipt {
    HostReceipt {
        source: source.clone(),
        first,
        last,
        kind,
    }
}

/// Reads the first new delta while the Hub is gone. Earlier non-delta frames are
/// left in replay too. The returned cursor is from the real host wire, not EventBus seq.
async fn offline_delta(socket: &mut BufReader<TcpStream>, previous: u64) -> (u64, String) {
    loop {
        let value = frame(socket).await;
        let seq = value["seq"].as_u64().unwrap();
        if seq <= previous || value["t"] != "out" {
            continue;
        }
        let inner: Value = serde_json::from_str(value["line"].as_str().unwrap()).unwrap();
        if inner["method"] == "item/agentMessage/delta" {
            let delta = inner["params"]["delta"].as_str().unwrap().to_owned();
            return (seq, delta);
        }
    }
}

async fn wait_turn(t: &TestHub, turn: MessageId) {
    tokio::time::timeout(wait_limit(), async {
        loop {
            if let Some(reason) = t.events("").await.iter().find_map(|e| match &e.kind {
                EventKind::AgentTurnCompleted {
                    message_id,
                    stop_reason,
                    ..
                } if *message_id == turn => Some(*stop_reason),
                _ => None,
            }) {
                assert_eq!(reason, StopReason::EndTurn);
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("native turn must complete following replay");
}

async fn stop(t: TestHub) -> tempfile::TempDir {
    let runtimes = t.paths.runtimes();
    let stopped = t.post("/v1/shutdown?stop_agents=true", json!({})).await;
    assert_eq!(stopped.status(), 202);
    t.hub.wait().await.unwrap();
    tokio::time::timeout(wait_limit(), async {
        while !crossagents_drivers::host::records(&runtimes).is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("host should terminate");
    t.home
}

#[tokio::test]
async fn unacknowledged_cursor_does_not_duplicate_a_durable_delta_and_lost_range_is_unknown() {
    let _serial = HOST_SERIAL.lock().await;
    let t = start(tempfile::tempdir().unwrap()).await;
    let agent = add(&t, "fixture").await;
    let db = t.paths.db();
    let offline = leave_during_turn(t, &agent, "[wait-steer] duplicate-source-cursor").await;
    let source = source(&offline.record);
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
    let t = start(offline.home).await;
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
        self::source(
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
    let t = start(offline.home).await;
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
    let home = stop(t).await;

    // The reopened logical session has a new physical source and starts at its own cursor.
    let t = start(home).await;
    let sent = t.send(agent.id, "fresh physical host").await;
    let turn = serde_json::from_value(sent["message_id"].clone()).unwrap();
    wait_turn(&t, turn).await;
    let record = crossagents_drivers::host::records(&t.paths.runtimes())
        .pop()
        .unwrap();
    let new_source = self::source(&record);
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
    stop(t).await;
}

#[tokio::test]
async fn real_host_does_not_ack_a_failed_sqlite_receipt() {
    let _serial = HOST_SERIAL.lock().await;
    let home = tempfile::tempdir().unwrap();
    let runtimes = home.path().join("runtimes");
    let db = home.path().join("receipts.sqlite");
    let store = Arc::new(SqliteStore::open(&db).await.unwrap());

    struct CloseOnCommit(Arc<SqliteStore>);
    #[async_trait::async_trait]
    impl HostCommitJournal for CloseOnCommit {
        async fn frontier(&self, source: &HostSource) -> Result<u64, CoreError> {
            self.0.frontier(source).await
        }
        async fn commit(&self, receipt: &HostReceipt) -> Result<HostCommit, CoreError> {
            // Fail the actual SQLite transaction, after a successful handshake.
            self.0.close().await;
            self.0.commit(receipt).await
        }
        async fn record_suppressed_replay(&self, cursor: &HostCursor) -> Result<(), CoreError> {
            self.0.record_suppressed_replay(cursor).await
        }
        async fn record_unknown_boundary(
            &self,
            boundary: &HostUnknownBoundary,
        ) -> Result<(), CoreError> {
            self.0.record_unknown_boundary(boundary).await
        }
    }
    host::enable_with_journal(
        host::Settings {
            command: vec![
                crossagents_bin().display().to_string(),
                "runtime-host".into(),
            ],
            dir: runtimes.clone(),
        },
        Arc::new(CloseOnCommit(store)),
    );
    let mut agent = launch(LaunchSpec {
        program: MOCK_AGENT.into(),
        args: vec!["app-server".into()],
        cwd: home.path().into(),
        env: vec![(
            "CODEX_HOME".into(),
            home.path().join("codex").display().to_string(),
        )],
        label: "receipt-fixture".into(),
        owner: Some("receipt-fixture".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    agent
        .stdin
        .write_all(format!("{initialize}\n").as_bytes())
        .await
        .unwrap();
    let exit = agent.process.exit_within(wait_limit()).await.unwrap();
    assert_eq!(exit.cause, crossagents_core::ExitCause::Lost);
    let record = host::records(&runtimes)
        .pop()
        .expect("disconnect must retain the host record");
    let (mut socket, hello) = peer(&record).await;
    assert_eq!(hello["replay"]["acknowledged"], 0);
    let replayed = frame(&mut socket).await;
    assert_eq!(replayed["seq"], 1);
    let reopened = SqliteStore::open(&db).await.unwrap();
    assert_eq!(reopened.frontier(&source(&record)).await.unwrap(), 0);
    reopened.close().await;
    socket
        .get_mut()
        .write_all(b"{\"t\":\"kill\"}\n")
        .await
        .unwrap();
    drop(socket);
    drop(agent);
    tokio::time::timeout(wait_limit(), async {
        while !host::records(&runtimes).is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("fixture host must terminate");
    host::disable();
}

#[tokio::test]
async fn sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("receipts.sqlite");
    let store = SqliteStore::open(&db).await.unwrap();
    let source = HostSource {
        id: "fixture".into(),
        started_at: chrono::Utc::now(),
    };
    assert!(
        store
            .commit(&receipt(&source, 3, 3, HostReceiptKind::DeliveryUnknown))
            .await
            .is_err()
    );
    assert_eq!(store.frontier(&source).await.unwrap(), 0);
    let missing = receipt(&source, 1, 9, HostReceiptKind::ReplayEvicted);
    assert_eq!(store.commit(&missing).await.unwrap(), HostCommit::Recorded);
    let unknown = HostUnknownBoundary {
        source: source.clone(),
        frontier: 9,
        kind: HostUnknownBoundaryKind::ConnectionLost,
    };
    store.record_unknown_boundary(&unknown).await.unwrap();
    assert_eq!(store.frontier(&source).await.unwrap(), 9);
    let delta = receipt(&source, 10, 10, HostReceiptKind::DeliveryUnknown);
    assert_eq!(store.commit(&delta).await.unwrap(), HostCommit::Recorded);
    store.close().await;
    assert!(
        store
            .commit(&receipt(&source, 11, 11, HostReceiptKind::DeliveryUnknown))
            .await
            .is_err()
    );
    let reopened = SqliteStore::open(&db).await.unwrap();
    assert_eq!(
        reopened.host_unknown_boundaries(&source).await.unwrap(),
        [unknown]
    );
    assert_eq!(
        reopened.commit(&delta).await.unwrap(),
        HostCommit::PreviouslyRecorded
    );
    let cursor = HostCursor {
        source: source.clone(),
        seq: 10,
    };
    reopened.record_suppressed_replay(&cursor).await.unwrap();
    reopened.record_suppressed_replay(&cursor).await.unwrap();
    assert_eq!(
        reopened.host_suppressed_replays(&source).await.unwrap(),
        [cursor]
    );
    assert_eq!(
        reopened.host_delivery_receipts(&source).await.unwrap(),
        [missing, delta]
    );
    let new_source = HostSource {
        started_at: source.started_at + chrono::Duration::seconds(1),
        ..source.clone()
    };
    assert_eq!(reopened.frontier(&new_source).await.unwrap(), 0);
    assert_eq!(
        reopened
            .commit(&receipt(
                &new_source,
                1,
                1,
                HostReceiptKind::DeliveryUnknown
            ))
            .await
            .unwrap(),
        HostCommit::Recorded
    );
}
