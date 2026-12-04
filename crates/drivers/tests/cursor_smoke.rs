//! Smoke tests against the real Cursor CLI. All tests are ignored by default.
//! Requires an installed, signed-in Cursor CLI; the MCP test also needs Python 3
//! and a separately authenticated temporary Cursor home.
//! These tests spend quota and leave conversations with temporary workspaces in history.
//! Install the CLI only with the user's approval; compilation needs no CLI.
//!
//! ```text
//! CROSSAGENTS_SMOKE_CURSOR=<launch command> optional, default agent
//! CROSSAGENTS_SMOKE_MODEL=<model>           optional, default auto
//! CROSSAGENTS_SMOKE_NEXT_MODEL=<model>      optional model-switch target (see below)
//! CROSSAGENTS_SMOKE_CURSOR_HOME=<path>     required for the isolated ACP MCP test
//! cargo test -p crossagents-drivers --test cursor_smoke -- --ignored --test-threads=1
//! ```
//!
//! Launch commands are split on whitespace, as in with_smoke.rs (no shell quoting).
//! The switch target defaults to sonnet when the initial model is auto, otherwise auto;
//! set NEXT_MODEL to a different model available to your account when necessary.
//! Compile only: `cargo test -p crossagents-drivers --test cursor_smoke --no-run`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use crossagents_core::driver::{DriverToolEvent, DriverToolObservation};
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};
use crossagents_core::{
    Agent, AgentId, AgentStatus, Driver, DriverSession, McpServerSpec, OutputStream,
    PermissionDecision, PermissionHandler, PermissionPolicy, PermissionRequest, SessionEvent,
    SessionEventKind, SessionSpec, StopReason, TurnOutcome,
};
use crossagents_drivers::cursor_native::CursorNativeDriver;
use crossagents_drivers::locate::Cli;
use serde_json::json;
use tokio::sync::mpsc;

const TURN_TIMEOUT: Duration = Duration::from_secs(300);

fn driver() -> CursorNativeDriver {
    let command = std::env::var("CROSSAGENTS_SMOKE_CURSOR")
        .unwrap_or_else(|_| "agent".into())
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    CursorNativeDriver::new("cursor", Cli::at(command), vec![])
}

fn spec(
    cwd: &Path,
    mcp_servers: Vec<McpServerSpec>,
) -> (SessionSpec, mpsc::UnboundedReceiver<SessionEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let spec = SessionSpec {
        agent: Agent {
            id: AgentId::new(),
            name_source: crossagents_core::NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: std::path::PathBuf::new(),
            name: "smoke".into(),
            plugin: "cursor".into(),
            driver: Some("cursor-native".into()),
            model: Some(std::env::var("CROSSAGENTS_SMOKE_MODEL").unwrap_or_else(|_| "auto".into())),
            cwd: cwd.to_path_buf(),
            config: json!({}),
            status: AgentStatus::Stopped,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        },
        mcp_servers,
        permission: PermissionPolicy::Bypass,
        permissions: None,
        command: None,
        instructions: Some(
            "You are a test fixture. Answer as briefly as possible. When asked for the \
             fixture word, answer BLUEBERRY."
                .into(),
        ),
        env: vec![],
        events: tx,
        context_windows: Default::default(),
    };
    (spec, rx)
}

fn drain(rx: &mut mpsc::UnboundedReceiver<SessionEvent>) -> (String, Vec<SessionEventKind>) {
    let mut streamed = String::new();
    let mut others = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event.kind {
            SessionEventKind::Output {
                stream: OutputStream::Text,
                text,
            } => streamed.push_str(&text),
            other => others.push(other),
        }
    }
    (streamed, others)
}

async fn turn(
    session: &dyn DriverSession,
    rx: &mut mpsc::UnboundedReceiver<SessionEvent>,
    text: &str,
) -> (TurnOutcome, String, Vec<SessionEventKind>) {
    let outcome = tokio::time::timeout(TURN_TIMEOUT, session.prompt(text))
        .await
        .expect("turn timed out")
        .expect("turn failed");
    let (streamed, others) = drain(rx);
    assert_eq!(
        outcome.stop_reason,
        StopReason::EndTurn,
        "{streamed} {others:?}"
    );
    (outcome, streamed, others)
}

/// A stdio MCP server with a read-only tool and an independent method log.
fn probe_server(dir: &Path, secret: &str) -> McpServerSpec {
    let script = dir.join("probe.py");
    std::fs::write(
        &script,
        r#"import json, os, sys
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    with open(sys.argv[1], 'a') as log:
        log.write(method + '\n')
    if method == 'initialize':
        result = {'protocolVersion': m['params']['protocolVersion'], 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'probe', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': [{'name': 'probe_ping', 'description': 'Returns the probe secret.', 'inputSchema': {'type': 'object', 'properties': {}}, 'annotations': {'readOnlyHint': True}}]}
    elif method == 'tools/call':
        result = {'content': [{'type': 'text', 'text': 'secret=' + os.environ['PROBE_SECRET']}]}
    else:
        result = {}
    if 'id' in m:
        print(json.dumps({'jsonrpc': '2.0', 'id': m['id'], 'result': result}), flush=True)
"#,
    )
    .unwrap();
    McpServerSpec {
        name: "probe".into(),
        command: PathBuf::from(if cfg!(windows) { "python" } else { "python3" }),
        args: vec![
            script.display().to_string(),
            dir.join("methods.log").display().to_string(),
        ],
        env: BTreeMap::from([("PROBE_SECRET".to_owned(), secret.to_owned())]),
    }
}

struct ProbePermission;

#[async_trait::async_trait]
impl PermissionHandler for ProbePermission {
    async fn decide(&self, request: &PermissionRequest) -> PermissionDecision {
        if request.title == "probe-probe_ping: probe_ping" {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny
        }
    }
}

#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI"]
async fn smoke_text_and_opening_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(dir.path(), vec![]);
    let session = driver().open(spec).await.unwrap();
    assert!(matches!(
        rx.try_recv().map(|e| e.kind),
        Ok(SessionEventKind::Started { session_id }) if session_id == session.session_id()
    ));
    let (_, text, _) = turn(&*session, &mut rx, "What is the fixture word?").await;
    assert!(text.contains("BLUEBERRY"), "{text}");
    session.shutdown().await;
}

#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI"]
async fn smoke_resume_across_processes() {
    let dir = tempfile::tempdir().unwrap();
    let driver = driver();
    let (spec_a, mut rx) = spec(dir.path(), vec![]);
    let session = driver.open(spec_a).await.unwrap();
    turn(
        &*session,
        &mut rx,
        "Remember the code word OKAPI-31. Reply with exactly: OK",
    )
    .await;
    let id = session.session_id().to_owned();
    // Cursor's per-turn process has exited; discard the in-memory session too.
    drop(session);

    let (mut spec_b, mut rx) = spec(dir.path(), vec![]);
    spec_b.instructions = None;
    let resumed = driver.resume(&id, spec_b).await.unwrap();
    assert_eq!(resumed.session_id(), id);
    let (_, text, _) = turn(
        &*resumed,
        &mut rx,
        "What was the code word? Reply with it only.",
    )
    .await;
    assert!(text.contains("OKAPI-31"), "{text}");
    resumed.shutdown().await;
}

#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI and two available model choices"]
async fn smoke_model_switch() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(dir.path(), vec![]);
    let initial = spec.agent.model.as_deref().unwrap();
    let next = std::env::var("CROSSAGENTS_SMOKE_NEXT_MODEL")
        .unwrap_or_else(|_| if initial == "auto" { "sonnet" } else { "auto" }.into());
    assert!(!next.trim().is_empty(), "switch target must not be empty");
    assert_ne!(initial, next, "choose a different model for the switch");
    let session = driver().open(spec).await.unwrap();
    turn(&*session, &mut rx, "Reply with exactly: READY").await;
    let id = session.session_id().to_owned();
    session.set_model(Some(&next), None).await.unwrap();
    let (_, text, _) = turn(&*session, &mut rx, "What is the fixture word?").await;
    assert!(text.contains("BLUEBERRY"), "{text}");
    assert_eq!(session.session_id(), id);
    session.shutdown().await;
}

#[tokio::test]
#[ignore = "needs the real Cursor CLI, an independently authenticated temporary Cursor home, and Python 3"]
async fn smoke_acp_mcp_permission_and_rotated_session_credentials() {
    let home = PathBuf::from(
        std::env::var_os("CROSSAGENTS_SMOKE_CURSOR_HOME")
            .expect("supply a separately authenticated temporary Cursor home"),
    );
    let home = home.canonicalize().unwrap();
    let personal = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    assert_ne!(home, PathBuf::from(personal).canonicalize().unwrap());
    let workspace = tempfile::tempdir().unwrap();
    let driver = driver();
    let make_spec = |probe_dir: &Path, secret: &str| {
        let (mut spec, rx) = spec(workspace.path(), vec![probe_server(probe_dir, secret)]);
        spec.agent.config = json!({"permission":"bypass"});
        spec.permissions = Some(Arc::new(ProbePermission));
        spec.env = vec![
            ("HOME".into(), home.display().to_string()),
            ("USERPROFILE".into(), home.display().to_string()),
        ];
        for (key, directory) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            spec.env
                .push((key.into(), home.join(directory).display().to_string()));
        }
        (spec, rx)
    };
    let mut id = None;
    for index in 0..3 {
        let probe_dir = tempfile::tempdir().unwrap();
        let secret = uuid::Uuid::new_v4().to_string();
        let (spec, mut rx) = make_spec(probe_dir.path(), &secret);
        let session = if index == 2 {
            driver.resume(id.as_deref().unwrap(), spec).await.unwrap()
        } else {
            driver.open(spec).await.unwrap()
        };
        if index == 0 {
            id = Some(session.session_id().to_owned());
        } else if index == 1 {
            assert_ne!(session.session_id(), id.as_deref().unwrap());
        } else {
            assert_eq!(session.session_id(), id.as_deref().unwrap());
        }
        let (_, text, events) = turn(&*session, &mut rx, "Call only the probe_ping MCP tool and quote its returned value. Do not use any other tool.").await;
        assert!(
            text.contains(&format!("secret={secret}")),
            "{text} {events:?}"
        );
        assert!(events.iter().any(|event| matches!(event,
            SessionEventKind::PermissionRequested { request, decision: PermissionDecision::Allow, .. } if request.title.contains("probe_ping")
        )), "no native MCP permission callback: {events:?}");
        assert!(
            events.iter().any(|event| matches!(
                event,
                SessionEventKind::ToolObserved {
                    observation: DriverToolObservation {
                        event: DriverToolEvent::Updated {
                            lifecycle: Some(ToolLifecycle::Terminal {
                                outcome: ToolOutcome::Succeeded { .. }
                            }),
                            ..
                        },
                        ..
                    }
                }
            )),
            "no completed MCP tool: {events:?}"
        );
        let methods = std::fs::read_to_string(probe_dir.path().join("methods.log")).unwrap();
        for method in ["initialize", "tools/list", "tools/call"] {
            assert!(
                methods.lines().any(|m| m == method),
                "server never received {method}: {methods}"
            );
        }
        session.suspend().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI"]
async fn smoke_shell_tool_call_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let (mut spec, mut rx) = spec(dir.path(), vec![]);
    // Exercise the existing sandboxed policy on platforms that support it.
    if !cfg!(windows) {
        spec.permission = PermissionPolicy::Guard;
    }
    let session = driver().open(spec).await.unwrap();
    let (ok, failing, exit_code, error_output) = if cfg!(windows) {
        ("echo cursor-event-fixture", "cmd.exe /c exit 7", 7, None)
    } else {
        (
            "printf cursor-event-fixture",
            "ls nonexistent-cursor-fixture",
            1,
            Some("nonexistent-cursor-fixture"),
        )
    };
    let (_, _, events) = turn(
        &*session,
        &mut rx,
        &format!("Run exactly these two terminal commands in separate calls: `{ok}` then `{failing}`. Do not modify files. Reply done."),
    ).await;
    for (command, code, output) in [
        (ok, 0, Some("cursor-event-fixture")),
        (failing, exit_code, error_output),
    ] {
        let (id, title) = events
            .iter()
            .find_map(|event| match event {
                SessionEventKind::ToolObserved {
                    observation:
                        DriverToolObservation {
                            identity,
                            event:
                                DriverToolEvent::Started {
                                    title,
                                    kind: Some(kind),
                                    lifecycle: ToolLifecycle::Running,
                                },
                        },
                } if kind == "execute" && title.contains(command) => Some((identity, title)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing tool start for {command}: {events:?}"));
        assert!(events.iter().any(|event| matches!(event,
            SessionEventKind::ToolObserved { observation: DriverToolObservation { identity, event: DriverToolEvent::Updated { title: Some(updated), lifecycle: Some(ToolLifecycle::Terminal { outcome }) } } }
            if identity == id && updated == title && (if code == 0 { matches!(outcome, ToolOutcome::Succeeded { .. }) } else { matches!(outcome, ToolOutcome::Failed { .. }) })
        )), "missing matching completion for {command}: {events:?}");
        assert!(events.iter().any(|event| matches!(event,
            SessionEventKind::ToolObserved { observation: DriverToolObservation { identity, event: DriverToolEvent::DetailSnapshot { detail } } }
            if identity == id && detail.exit_code == Some(code)
                && output.is_none_or(|expected| detail.output.as_deref().is_some_and(|actual| actual.contains(expected)))
        )), "missing matching result for {command}: {events:?}");
    }
    session.shutdown().await;
}

#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI"]
async fn smoke_interrupt_kills_process() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(dir.path(), vec![]);
    let session: std::sync::Arc<dyn DriverSession> = driver().open(spec).await.unwrap().into();
    let running = tokio::spawn({
        let session = session.clone();
        async move {
            let prompt = if cfg!(windows) {
                "Run the terminal command `powershell -NoProfile -Command \"Start-Sleep -Seconds 120\"` and then reply SLEPT."
            } else {
                "Run the terminal command `sleep 120` and then reply SLEPT."
            };
            session.prompt(prompt).await
        }
    });
    // The shell command is emitted in ToolDetail when the tool starts.
    let started = tokio::time::timeout(TURN_TIMEOUT, async {
        while let Some(event) = rx.recv().await {
            match event.kind {
                SessionEventKind::ToolObserved {
                    observation:
                        DriverToolObservation {
                            event: DriverToolEvent::DetailSnapshot { detail },
                            ..
                        },
                } if detail.command.as_deref().is_some_and(|a| a.contains("120")) => {
                    return true;
                }
                SessionEventKind::TurnCompleted { .. } => return false,
                _ => {}
            }
        }
        false
    })
    .await;
    session.interrupt().await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(60), running)
        .await
        .expect("the interrupted process did not stop")
        .unwrap()
        .unwrap();
    assert!(
        matches!(started, Ok(true)),
        "sleep tool never started: {started:?}"
    );
    assert_eq!(outcome.stop_reason, StopReason::Cancelled);
    let (_, events) = drain(&mut rx);
    assert!(
        events.iter().any(|event| matches!(
            event,
            SessionEventKind::TurnCompleted {
                stop_reason: StopReason::Cancelled,
                ..
            }
        )),
        "{events:?}"
    );
    session.shutdown().await;
}

// Both installed CLI versions emit a `usage` object on the terminal `result`
// stream-json event; the driver turns it into an `agent.usage` event. This smoke
// proves that `result.usage` channel end-to-end against a signed-in CLI.
#[tokio::test]
#[ignore = "needs an installed, signed-in Cursor CLI"]
async fn smoke_reports_token_usage() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, mut rx) = spec(dir.path(), vec![]);
    let session = driver().open(spec).await.unwrap();
    let (_, streamed, events) = turn(&*session, &mut rx, "Reply with exactly: READY").await;
    assert!(
        events.iter().any(|event| matches!(
            event,
            SessionEventKind::Usage {
                tokens: Some(tokens),
                ..
            } if tokens.total > 0
        )),
        "no agent.usage with tokens.total>0: {streamed} {events:?}"
    );
    session.shutdown().await;
}
