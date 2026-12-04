//! Agents outlive the hub: a restarted hub takes over the
//! codex app-server left running in its runtime host, the turn that was running finishes,
//! and the same process serves the next turn. A host that died meanwhile is not taken
//! over: its turn is closed as `interrupted`.

mod common;

use std::time::Duration;

use common::{TestHub, pid_in, wait_limit};
use common::host::{hosted_hub, stop_hosted_hub, wait_persisted_turn};
use crossagents_api_types::{EventKind, StopReason};
use serde_json::{Value, json};

async fn add_codex(t: &TestHub) -> crossagents_core::Agent {
    add(t, "cx", "codex", "mock-codex").await
}

async fn add(t: &TestHub, name: &str, plugin: &str, model: &str) -> crossagents_core::Agent {
    let resp = t.post_expect(
            "/v1/agents",
            json!({ "name": name, "plugin": plugin, "model": model,
                    "cwd": t.home.path().display().to_string() }), 201).await;
    resp.json().await.unwrap()
}

/// Runtime host settings are process-wide: these tests take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn a_restarted_hub_takes_over_running_agents() {
    takes_over(
        "codex",
        "mock-codex",
        "echo(model=mock-codex,effort=medium): [sleep 6000] long",
    )
    .await;
}

#[tokio::test]
async fn a_turn_whose_host_died_is_interrupted() {
    host_died_is_interrupted().await;
}

/// A hub stops while the agent's long turn runs; the next hub takes the process over, the
/// turn ends there with the answer `echo`, and the same process serves the next turn.
async fn takes_over(plugin: &str, model: &str, echo: &str) {
    let _serial = SERIAL.lock().await;
    let t = hosted_hub(tempfile::tempdir().unwrap(), true).await;
    let agent = add(&t, "worker", plugin, model).await;

    let mut w = t.watch().await;
    t.send(agent.id, "[pid]").await;
    w.until("first turn", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    let pid = pid_in(&w.output());

    // A long turn is running when the hub goes.
    let sent = t.send(agent.id, "[sleep 6000] long").await;
    let long: crossagents_api_types::MessageId =
        serde_json::from_value(sent["message_id"].clone()).unwrap();
    w.until("long turn started", common::started(long))
    .await;
    let runtimes = t.paths.runtimes();
    let home = t.leave().await;
    assert_eq!(
        crossagents_drivers::host::records(&runtimes).len(),
        1,
        "the {plugin} process's host keeps running"
    );

    // The next hub takes it over; the long turn ends there.
    let t = hosted_hub(home, true).await;
    let adopted: Value = t.get_json(&format!("/v1/agents/{}", agent.id)).await;
    assert_eq!(adopted["status"], "running", "{adopted}");
    let completed = wait_persisted_turn(&t, long).await;
    assert!(matches!(completed.kind, EventKind::AgentTurnCompleted { stop_reason: StopReason::EndTurn, .. }));
    let events = t.events("").await;
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.kind, EventKind::AgentAdopted { message_id, .. } if *message_id == Some(long)))
    );
    let output: String = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::AgentOutput { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(output.contains(echo), "{output}");

    // Same process for the next turn.
    let mut w = t.watch().await;
    t.send(agent.id, "[pid]").await;
    w.until("turn after takeover", |e| {
        matches!(e.kind, EventKind::AgentTurnCompleted { .. })
    })
    .await;
    assert_eq!(pid_in(&w.output()), pid);

    // Stopping with the agents ends the host too.
    stop_hosted_hub(t).await;
}

async fn host_died_is_interrupted() {
    let _serial = SERIAL.lock().await;
    let t = hosted_hub(tempfile::tempdir().unwrap(), true).await;
    let cx = add_codex(&t).await;
    let mut w = t.watch().await;
    let sent = t.send(cx.id, "[slow]").await;
    let slow: crossagents_api_types::MessageId =
        serde_json::from_value(sent["message_id"].clone()).unwrap();
    w.until("slow turn started", common::started(slow))
    .await;
    let runtimes = t.paths.runtimes();
    let home = t.leave().await;

    // The host is killed from outside while no hub is there.
    let records = crossagents_drivers::host::records(&runtimes);
    assert_eq!(records.len(), 1);
    kill(records[0].host_pid);
    if let Some(pid) = records[0].child_pid {
        kill(pid);
    }
    let deadline = tokio::time::Instant::now() + wait_limit();
    for pid in std::iter::once(records[0].host_pid).chain(records[0].child_pid) {
        while alive(pid) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "pid {pid} still alive after kill"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    while tokio::net::TcpStream::connect(("127.0.0.1", records[0].port))
        .await
        .is_ok()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "host port {} still accepting after kill",
            records[0].port
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let t = hosted_hub(home, true).await;
    let events = t.events("").await;
    let completed = events.iter().find_map(|e| match &e.kind {
        EventKind::AgentTurnCompleted {
            message_id,
            stop_reason,
            ..
        } if *message_id == slow => Some(*stop_reason),
        _ => None,
    });
    assert_eq!(completed, Some(StopReason::Interrupted));
    let agent: Value = t.get_json(&format!("/v1/agents/{}", cx.id)).await;
    assert_eq!(agent["status"], "stopped", "{agent}");
    assert!(crossagents_drivers::host::records(&runtimes).is_empty());

    // The agent works again: it resumes its thread in a new process.
    let mut w = t.watch().await;
    t.send(cx.id, "again").await;
    let done = w
        .until("turn after the loss", |e| {
            matches!(e.kind, EventKind::AgentTurnCompleted { .. })
        })
        .await;
    assert!(matches!(
        done.kind,
        EventKind::AgentTurnCompleted {
            stop_reason: StopReason::EndTurn,
            ..
        }
    ));
    stop_hosted_hub(t).await;
}

fn kill(pid: u32) {
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    } else {
        std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
    };
    let _ = status;
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\"")))
    } else {
        let kill_ok = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !kill_ok {
            return false;
        }
        // `host_pid` is a direct child of this test process, so after SIGKILL it remains a
        // zombie (`Z`) until this process exits; treat zombies as gone.
        !std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout)
                        .trim_start()
                        .starts_with('Z')
            })
    }
}
