//! Shared real runtime-host setup, recovery and shutdown across host contracts.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossagents_core::driver::host_delivery::{HostReceipt, HostReceiptKind, HostSource};
use crossagents_core::{Agent, DriverKind, Event, EventKind, MessageId};
use crossagents_drivers::host::{self, HostRecord};
use crossagents_plugins::PluginConfig;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::{MOCK_AGENT, TestHub, crossagents_bin, wait_limit};

/// Hosted sessions deliberately survive a normal Hub drop. A failed test cannot leave
/// those processes behind (on Windows they also keep the fixture executables locked).
pub struct PanicHostCleanup(PathBuf);

impl PanicHostCleanup {
    pub fn new(runtimes: PathBuf) -> Self {
        Self(runtimes)
    }
}

impl Drop for PanicHostCleanup {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        for record in host::records(&self.0) {
            // Authenticate to the private fixture host before requesting termination or
            // using its PID. This also detects a stale record whose process has gone.
            if let Err(err) = request_host_kill(&record) {
                eprintln!("panic cleanup: host {} could not be contacted: {err}", record.id);
                continue;
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let path = self.0.join(format!("{}.json", record.id));
            while path.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            if path.exists() && request_host_kill(&record).is_ok() {
                // An exited host may be retaining unacknowledged delivery frames after
                // the panicking Hub detached. Finish only this fixture's authenticated tree.
                terminate_fixture_host(&record);
            }
        }
    }
}

fn request_host_kill(record: &HostRecord) -> std::io::Result<()> {
    use std::net::{SocketAddr, TcpStream};
    let addr = SocketAddr::from(([127, 0, 0, 1], record.port));
    let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    writeln!(socket, "{}", json!({"t":"hello","id":record.id,"token":record.token}))?;
    let mut line = String::new();
    std::io::BufReader::new(&mut socket).read_line(&mut line)?;
    let hello: Value = serde_json::from_str(&line).map_err(std::io::Error::other)?;
    if hello["t"] != "hello" {
        return Err(std::io::Error::other("runtime host refused cleanup"));
    }
    if let Err(err) = writeln!(socket, "{}", json!({"t":"kill"})) {
        eprintln!("panic cleanup: host {} kill command failed: {err}", record.id);
        terminate_fixture_host(record);
    }
    Ok(())
}

#[cfg(windows)]
fn terminate_fixture_host(record: &HostRecord) {
    use crossagents_core::process::NoWindow;
    let outcome = std::process::Command::new("taskkill")
        .no_window()
        .args(["/PID", &record.host_pid.to_string(), "/T", "/F"])
        .output();
    match outcome {
        Ok(output) => eprintln!(
            "panic cleanup: taskkill host {}: {}\n{}{}",
            record.host_pid, output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(err) => eprintln!("panic cleanup: cannot terminate host {}: {err}", record.host_pid),
    }
}

#[cfg(unix)]
fn terminate_fixture_host(record: &HostRecord) {
    if let Some(pid) = record.child_pid {
        crossagents_core::process::kill_group(pid);
    }
    crossagents_core::process::kill_group(record.host_pid);
}

pub async fn hosted_hub(home: tempfile::TempDir, stream_vendors: bool) -> TestHub {
    TestHub::start_in(home, |config| {
        super::native::codex(config);
        if stream_vendors {
            for (plugin, driver) in [
                ("claude", DriverKind::ClaudeNative),
                ("codebuddy", DriverKind::CodebuddyNative),
            ] {
                config.plugins.insert(
                    plugin.into(),
                    PluginConfig {
                        driver: Some(driver),
                        native_command: vec![MOCK_AGENT.into(), "stream-json".into()],
                        models: vec![format!("mock-{plugin}")],
                        ..Default::default()
                    },
                );
            }
        }
        config.mcp_command = Some(vec![]);
        config.runtime_host = Some(vec![
            crossagents_bin().display().to_string(),
            "runtime-host".into(),
        ]);
    })
    .await
}

/// Waits for the durable completion (including a turn finished before the Hub restarted).
pub async fn wait_persisted_turn(t: &TestHub, id: MessageId) -> Event {
    tokio::time::timeout(wait_limit(), async {
        loop {
            if let Some(event) = t.events("").await.into_iter().find(|event| {
                matches!(event.kind, EventKind::AgentTurnCompleted { message_id, .. } if message_id == id)
            }) {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("turn completion was not persisted")
}

pub async fn stop_hosted_hub(t: TestHub) -> tempfile::TempDir {
    let runtimes = t.paths.runtimes();
    let _cleanup = PanicHostCleanup::new(runtimes.clone());
    t.post_expect("/v1/shutdown?stop_agents=true", json!({}), 202)
        .await;
    t.hub.wait().await.unwrap();
    tokio::time::timeout(wait_limit(), async {
        while !crossagents_drivers::host::records(&runtimes).is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("runtime host still running");
    t.home
}

pub struct OfflineTurn {
    pub home: tempfile::TempDir,
    pub record: HostRecord,
    pub message: MessageId,
    pub before: u64,
    pub thread: String,
    pub vendor_turn: String,
}

pub async fn leave_during_turn(t: TestHub, agent: &Agent, prompt: &str) -> OfflineTurn {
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
pub async fn release_fixture(socket: &mut BufReader<TcpStream>, turn: &OfflineTurn) {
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

pub async fn peer(record: &HostRecord) -> (BufReader<TcpStream>, Value) {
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

pub async fn frame(socket: &mut BufReader<TcpStream>) -> Value {
    let mut line = String::new();
    let n = tokio::time::timeout(wait_limit(), socket.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(n, 0, "host went away before observation");
    serde_json::from_str(&line).unwrap()
}

pub fn source(record: &HostRecord) -> HostSource {
    HostSource {
        id: record.id.clone(),
        started_at: record.started_at,
    }
}

pub fn receipt(source: &HostSource, first: u64, last: u64, kind: HostReceiptKind) -> HostReceipt {
    HostReceipt {
        source: source.clone(),
        first,
        last,
        kind,
    }
}

/// Reads the first new delta while the Hub is gone. Earlier non-delta frames are
/// left in replay too. The returned cursor is from the real host wire, not EventBus seq.
pub async fn offline_delta(socket: &mut BufReader<TcpStream>, previous: u64) -> (u64, String) {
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
