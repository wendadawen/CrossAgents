//! The ACP driver against the mock agent process.

mod common;

use std::time::Duration;

use common::{MOCK_AGENT, wait_limit};
use crossagents_core::driver::{DriverToolEvent, DriverToolObservation, DriverTurnRef};
use crossagents_core::tool_lifecycle::{ToolLifecycle, ToolOutcome};
use crossagents_core::{
    CoreError, Driver, DriverSession, OutputStream, PermissionPolicy, SessionEvent,
    SessionEventKind, StopReason,
};
use crossagents_drivers::acp::{AcpDriver, AcpLaunch, AcpOptions, AcpSession};
use tokio::sync::mpsc;

fn launch() -> AcpLaunch {
    AcpLaunch {
        program: MOCK_AGENT.into(),
        args: vec![],
        env: vec![],
        cwd: std::env::temp_dir(),
    }
}

async fn start(
    permission: PermissionPolicy,
    model: Option<&str>,
    instructions: Option<&str>,
) -> (AcpSession, mpsc::UnboundedReceiver<SessionEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let session = AcpSession::start(AcpOptions {
        launch: launch(),
        mcp_servers: vec![],
        permission,
        model: model.map(Into::into),
        instructions: instructions.map(Into::into),
        events: tx,
    })
    .await
    .unwrap();
    (session, rx)
}

fn drain_text(rx: &mut mpsc::UnboundedReceiver<SessionEvent>) -> (String, Vec<SessionEventKind>) {
    let mut text = String::new();
    let mut others = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event.kind {
            SessionEventKind::Output {
                stream: OutputStream::Text,
                text: t,
            } => text.push_str(&t),
            other => others.push(other),
        }
    }
    (text, others)
}

#[tokio::test]
async fn prompt_selects_model_and_mode_and_streams_output() {
    let (session, mut rx) = start(
        PermissionPolicy::Bypass,
        Some("haiku"),
        Some(
            "You are w1.

[note instructions]",
        ),
    )
    .await;
    assert_eq!(
        session.agent_info.as_ref().unwrap().name,
        "crossagents-mock-agent"
    );
    assert_eq!(session.session_id(), "mock-session");

    let outcome = session.prompt("hello").await.unwrap();
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert_eq!(outcome.turn_id, None);
    let (text, others) = drain_text(&mut rx);
    assert_eq!(
        text,
        "[instructions received] echo(model=mock-haiku,mode=bypassPermissions): hello"
    );
    assert!(
        others
            .iter()
            .any(|e| matches!(e, SessionEventKind::Usage { used: 42, .. }))
    );
    assert!(others.iter().any(|e| matches!(
        e,
        SessionEventKind::TurnCompleted {
            stop_reason: StopReason::EndTurn,
            ..
        }
    )));

    // Instructions are only sent once.
    session.prompt("again").await.unwrap();
    let (text, _) = drain_text(&mut rx);
    assert!(!text.contains("instructions"), "{text}");
    session.shutdown().await;
}

#[tokio::test]
async fn unknown_model_is_a_warning() {
    let (session, mut rx) = start(PermissionPolicy::Bypass, Some("gpt-9"), None).await;
    let (_, others) = drain_text(&mut rx);
    assert!(
        others.iter().any(
            |e| matches!(e, SessionEventKind::Warning { message } if message.contains("gpt-9"))
        ),
        "{others:?}"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn permissions_follow_policy() {
    let (session, mut rx) = start(PermissionPolicy::Bypass, None, None).await;
    session.prompt("[tool] go").await.unwrap();
    let (text, others) = drain_text(&mut rx);
    assert!(text.starts_with("permission=yes"), "{text}");
    assert!(others.iter().any(|e| matches!(
        e,
        SessionEventKind::ToolObserved { observation: DriverToolObservation { event: DriverToolEvent::Started { kind: Some(kind), title, lifecycle: ToolLifecycle::Pending }, .. } }
            if kind == "edit" && title == "Edit .github/workflows/ci.yml"
    )));
    assert!(others.iter().any(|e| matches!(
        e,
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
    )));
    let identity = others
        .iter()
        .find_map(|event| match event {
            SessionEventKind::ToolObserved {
                observation:
                    DriverToolObservation {
                        identity,
                        event: DriverToolEvent::Started { .. },
                    },
            } => Some(identity),
            _ => None,
        })
        .unwrap();
    assert_eq!(identity.session_id.as_deref(), Some(session.session_id()));
    assert_eq!(identity.turn, DriverTurnRef::SerialPrompt);
    assert!(identity.request_id.is_some() && identity.call_id.is_some());
    assert!(others.iter().any(|event| matches!(event,
        SessionEventKind::ToolObserved { observation: DriverToolObservation { identity: actual, event: DriverToolEvent::Updated { lifecycle: Some(ToolLifecycle::Terminal { outcome: ToolOutcome::Succeeded { .. } }), .. } } } if actual == identity
    )));
    session.shutdown().await;

    let (session, mut rx) = start(PermissionPolicy::Deny, None, None).await;
    session.prompt("[tool] go").await.unwrap();
    let (text, others) = drain_text(&mut rx);
    assert!(text.starts_with("permission=no"), "{text}");
    assert!(others.iter().any(|e| matches!(
        e,
        SessionEventKind::ToolObserved {
            observation: DriverToolObservation {
                event: DriverToolEvent::Updated {
                    lifecycle: Some(ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Failed { .. }
                    }),
                    ..
                },
                ..
            }
        }
    )));
    session.shutdown().await;
}

#[tokio::test]
async fn interrupt_stops_a_running_turn() {
    let (session, mut rx) = start(PermissionPolicy::Bypass, None, None).await;
    let session = std::sync::Arc::new(session);
    let turn = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("[slow]").await }
    });
    tokio::time::timeout(wait_limit(), async {
        while let Some(event) = rx.recv().await {
            if matches!(
                event.kind,
                SessionEventKind::Output {
                    stream: OutputStream::Text,
                    ref text,
                } if text.contains("working")
            ) {
                return;
            }
        }
        panic!("event channel closed before working output");
    })
    .await
    .expect("timed out waiting for working output");
    session.interrupt().await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::Cancelled);
    session.shutdown().await;
}

#[tokio::test]
async fn crash_is_reported() {
    let (session, mut rx) = start(PermissionPolicy::Bypass, None, None).await;
    assert!(session.prompt("[crash]").await.is_err());
    let exited = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(SessionEvent {
                kind: SessionEventKind::Exited { .. },
                ..
            }) = rx.recv().await
            {
                return;
            }
        }
    })
    .await;
    assert!(exited.is_ok(), "no Exited event");
}

#[tokio::test]
async fn shutdown_is_not_reported_as_exit() {
    let (session, mut rx) = start(PermissionPolicy::Bypass, None, None).await;
    session.shutdown().await;
    drop(session);
    let mut others = Vec::new();
    tokio::time::timeout(wait_limit(), async {
        while let Some(event) = rx.recv().await {
            others.push(event.kind);
        }
    })
    .await
    .expect("event channel did not close after shutdown");
    assert!(
        !others
            .iter()
            .any(|e| matches!(e, SessionEventKind::Exited { .. })),
        "{others:?}"
    );
}

#[tokio::test]
async fn optional_operations_are_unsupported() {
    let driver = AcpDriver::new("mock", vec![MOCK_AGENT.into()], vec![], None);
    let capabilities = driver.capabilities();
    assert!(!capabilities.resume);
    assert!(!capabilities.rollback);
    assert!(!capabilities.set_model);
    assert!(!capabilities.compaction);

    let (session, mut rx) = start(PermissionPolicy::Bypass, None, None).await;
    for result in [
        session.suspend().await,
        session.rollback("t", false).await,
        // The mock offers this model at startup, but generic ACP does not expose
        // switching models between turns.
        session.set_model(Some("haiku"), None).await,
        session.compact().await,
    ] {
        assert!(
            matches!(result, Err(CoreError::Unsupported(_))),
            "{result:?}"
        );
    }
    session.prompt("still here").await.unwrap();
    let (text, _) = drain_text(&mut rx);
    assert_eq!(
        text,
        "echo(model=mock-opus,mode=bypassPermissions): still here"
    );
    session.shutdown().await;
}
