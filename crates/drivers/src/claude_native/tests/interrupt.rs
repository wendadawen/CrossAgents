use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossagents_core::{
    DriverSession, MessageId, PermissionPolicy, Prompt, SessionEvent, SessionEventKind, StopReason,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::super::dialect::ClaudeHooks;
use super::super::shared::{PendingSteer, Shared, Turn, WriteCommand};
use super::super::wire::{self, Flavor};
use super::super::{CLEANUP_TIMEOUT, ClaudeSession, REQUEST_TIMEOUT};
use crate::launch::{BoxWrite, ProcessHandle};

/// A stdin that refuses every write, as a closed pipe does.
struct BrokenStdin;

impl tokio::io::AsyncWrite for BrokenStdin {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "stdin closed",
        )))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

struct TestKiller(tokio::sync::watch::Sender<Option<crate::launch::ExitInfo>>);
impl crate::launch::Killer for TestKiller {
    fn kill(&self) {
        let _ = self
            .0
            .send(Some(crate::launch::ExitInfo::from_code(None, true)));
    }
}

fn test_process() -> Arc<ProcessHandle> {
    let (tx, rx) = tokio::sync::watch::channel(None);
    Arc::new(ProcessHandle::new(None, None, rx, Arc::new(TestKiller(tx))))
}

fn test_session(shared: Arc<Shared>, process: Arc<ProcessHandle>) -> ClaudeSession {
    ClaudeSession {
        shared,
        process,
        command: vec![],
        cli: crate::locate::Cli::at(vec![]),
        flavor: Flavor::Claude,
        hooks: Arc::new(ClaudeHooks),
        last_limits: Mutex::new(None),
        adopted: Mutex::new(None),
    }
}

fn setup(
    steer: Option<MessageId>,
) -> (
    Arc<Shared>,
    oneshot::Receiver<StopReason>,
    mpsc::UnboundedReceiver<SessionEvent>,
) {
    let (_cli, stdin) = tokio::io::duplex(4096);
    setup_io(steer, Box::new(stdin), None)
}

fn setup_io(
    steer: Option<MessageId>,
    stdin: BoxWrite,
    process: Option<std::sync::Weak<ProcessHandle>>,
) -> (
    Arc<Shared>,
    oneshot::Receiver<StopReason>,
    mpsc::UnboundedReceiver<SessionEvent>,
) {
    let (events, rx) = mpsc::unbounded_channel();
    let (writer, queue) = mpsc::channel(32);
    let shared = Arc::new(Shared {
        session_id: "test".into(),
        writer,
        writer_task: Mutex::new(None),
        writer_gate: Mutex::new(()),
        pending: Mutex::default(),
        turn: Mutex::default(),
        translator: Mutex::default(),
        commands: Mutex::default(),
        turn_ends: Mutex::default(),
        events,
        permission: PermissionPolicy::Bypass,
        permissions: None,
        exited: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        control_unsupported: AtomicBool::new(false),
        program: "claude",
        flavor: Flavor::Claude,
        replay: Mutex::default(),
        stale_steers: Mutex::default(),
    });
    shared.start_writer(stdin, queue, process, Duration::from_secs(3));
    let (tx, ended) = oneshot::channel();
    let mut turn = shared.turn.lock().unwrap();
    turn.id = Some("turn".into());
    turn.waiter = Some(tx);
    turn.interrupted = true;
    if let Some(id) = steer {
        turn.steers.push(PendingSteer {
            id,
            snippet: "steer".into(),
        });
        turn.steered.push(id);
    }
    drop(turn);
    (shared, ended, rx)
}

fn result(id: &str) -> Value {
    json!({"type":"result", "subtype":"error_during_execution", "is_error":true, "user_message_uuid":id})
}
fn warnings(events: &mut mpsc::UnboundedReceiver<SessionEvent>) -> usize {
    let mut n = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event.kind, SessionEventKind::Warning { .. }) {
            n += 1;
        }
    }
    n
}
fn register(shared: &Shared) {
    let (tx, _rx) = oneshot::channel();
    shared
        .turn
        .lock()
        .unwrap()
        .interrupt_requests
        .push("req".into());
    shared.pending.lock().unwrap().insert("req".into(), tx);
}
async fn batch(shared: &Arc<Shared>, messages: &[Value]) {
    let text = messages
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
    let mut lines = tokio::io::BufReader::new(text.as_bytes()).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        shared.handle(serde_json::from_str(&line).unwrap());
    }
}

#[tokio::test]
async fn adjacent_response_and_result_keep_the_steer() {
    let steer = MessageId::new();
    let (shared, mut ended, mut events) = setup(Some(steer));
    register(&shared);
    batch(
        &shared,
        &[
            wire::control_success("req", json!({"still_queued":[steer.to_string()]})),
            result("turn"),
        ],
    )
    .await;
    assert!(ended.try_recv().is_err());
    assert_eq!(warnings(&mut events), 0);
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result(&steer.to_string()));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 0);
}

#[tokio::test]
async fn cancelled_interrupt_waiter_still_records_queued_answer() {
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup(Some(steer));
    register(&shared);
    shared.pending.lock().unwrap().remove("req");
    shared.handle(wire::control_success(
        "req",
        json!({"still_queued":[steer.to_string()]}),
    ));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    shared.handle(result(&steer.to_string()));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
}

#[tokio::test]
async fn empty_or_missing_queue_warns_and_plain_interrupt_ends() {
    for answer in [json!({"still_queued":[]}), json!({})] {
        let (shared, ended, mut events) = setup(Some(MessageId::new()));
        register(&shared);
        batch(
            &shared,
            &[wire::control_success("req", answer), result("turn")],
        )
        .await;
        assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
        assert_eq!(warnings(&mut events), 1);
    }
    let (shared, ended, mut events) = setup(None);
    shared.handle(result("turn"));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 0);
}

#[tokio::test]
async fn control_failure_and_result_do_not_hold_the_turn() {
    let (shared, ended, mut events) = setup(Some(MessageId::new()));
    register(&shared);
    batch(
        &shared,
        &[wire::control_error("req", "failed"), result("turn")],
    )
    .await;
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);
}

#[tokio::test]
async fn overlapping_interrupts_keep_the_first_queued_answer() {
    let steer = MessageId::new();
    let (shared, mut ended, mut events) = setup(Some(steer));
    register(&shared);
    let (tx, _rx) = oneshot::channel();
    shared
        .turn
        .lock()
        .unwrap()
        .interrupt_requests
        .push("req2".into());
    shared.pending.lock().unwrap().insert("req2".into(), tx);
    batch(
        &shared,
        &[
            wire::control_success("req", json!({"still_queued":[steer.to_string()]})),
            wire::control_success("req2", json!({"still_queued":[]})),
            result("turn"),
        ],
    )
    .await;
    assert!(ended.try_recv().is_err());
    assert_eq!(warnings(&mut events), 0);
    shared.handle(result(&steer.to_string()));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
}

#[tokio::test]
async fn first_interrupt_response_then_result_precedes_second_response() {
    let steer = MessageId::new();
    let (shared, mut ended, mut events) = setup(Some(steer));
    register(&shared);
    let (tx, _rx) = oneshot::channel();
    shared
        .turn
        .lock()
        .unwrap()
        .interrupt_requests
        .push("req2".into());
    shared.pending.lock().unwrap().insert("req2".into(), tx);

    batch(
        &shared,
        &[
            wire::control_success("req", json!({"still_queued":[steer.to_string()]})),
            result("turn"),
        ],
    )
    .await;
    assert!(ended.try_recv().is_err());
    assert_eq!(warnings(&mut events), 0);
    shared.handle(wire::control_success("req2", json!({"still_queued":[]})));
    assert!(shared.turn.lock().unwrap().keep_queued);
    shared.handle(result(&steer.to_string()));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 0);
}

#[tokio::test]
async fn previous_turn_interrupt_response_does_not_affect_next_turn() {
    let (shared, ended, mut events) = setup(Some(MessageId::new()));
    register(&shared);
    shared.handle(result("turn"));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);

    let next_steer = MessageId::new();
    let (tx, mut next) = oneshot::channel();
    {
        let mut turn = shared.turn.lock().unwrap();
        assert!(turn.interrupt_requests.is_empty());
        turn.id = Some("next".into());
        turn.waiter = Some(tx);
        turn.interrupted = true;
        turn.steers.push(PendingSteer {
            id: next_steer,
            snippet: "next steer".into(),
        });
        turn.steered.push(next_steer);
    }
    shared.handle(wire::control_success(
        "req",
        json!({"still_queued":["old"]}),
    ));
    assert!(!shared.turn.lock().unwrap().keep_queued);
    assert!(next.try_recv().is_err());
    shared.handle(result("next"));
    assert_eq!(next.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);
}

#[tokio::test]
async fn result_before_response_ends_and_warns() {
    let (shared, ended, mut events) = setup(Some(MessageId::new()));
    register(&shared);
    batch(
        &shared,
        &[
            result("turn"),
            wire::control_success("req", json!({"still_queued":["steer"]})),
        ],
    )
    .await;
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);
}

#[tokio::test]
async fn read_separate_steer_waits_for_its_result_after_failed_prompt() {
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup(Some(steer));
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    register(&shared);
    // The steer was already read, so the response can have an empty queue.
    shared.handle(wire::control_success("req", json!({"still_queued":[]})));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    shared.handle(result(&steer.to_string()));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
}

#[tokio::test]
async fn separate_steer_keeps_prompt_error_as_stop_reason() {
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup(Some(steer));
    shared.turn.lock().unwrap().interrupted = false;
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    shared.handle(json!({"type":"result", "subtype":"success", "is_error":false, "user_message_uuid":steer.to_string()}));
    assert_eq!(ended.await.unwrap(), StopReason::Error);
}

#[tokio::test]
async fn unrelated_replay_uuid_does_not_prove_steer_was_read() {
    let (shared, ended, mut events) = setup(Some(MessageId::new()));
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":MessageId::new().to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);
}

#[tokio::test]
async fn codebuddy_failure_without_correlatable_echo_ends_immediately() {
    let (shared, ended, mut events) = setup(Some(MessageId::new()));
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"result", "subtype":"error_during_execution", "is_error":true, "uuid":MessageId::new().to_string()}));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    assert_eq!(warnings(&mut events), 1);
}

#[tokio::test]
async fn read_merged_steer_does_not_hold_failed_prompt() {
    let steer = MessageId::new();
    let (shared, ended, _) = setup(Some(steer));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
}

#[tokio::test]
async fn exit_releases_waiting_separate_steer() {
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup(Some(steer));
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    shared.ended();
    assert!(ended.await.is_err());
}

#[tokio::test]
async fn second_interrupt_releases_waiting_separate_steer() {
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup(Some(steer));
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    let session = Arc::new(test_session(shared, test_process()));
    let interrupt = tokio::spawn(async move { session.interrupt().await });
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), ended)
            .await
            .unwrap()
            .unwrap(),
        StopReason::Cancelled
    );
    interrupt.abort();
}

#[tokio::test]
async fn blocked_pipe_breaks_session_and_releases_prompt_and_permission() {
    let (_reader, writer) = tokio::io::duplex(8);
    let process = test_process();
    let (shared, _, mut events) =
        setup_io(None, Box::new(writer), Some(Arc::downgrade(&process)));
    *shared.turn.lock().unwrap() = Turn::default();
    let session = Arc::new(test_session(shared.clone(), process.clone()));
    let prompt_session = session.clone();
    let prompt = tokio::spawn(async move { prompt_session.prompt(&"x".repeat(8192)).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let answer_shared = shared.clone();
    let answer = tokio::spawn(async move {
        answer_shared.answer(json!({"type":"control_request", "request_id":"permission", "request":{"subtype":"can_use_tool", "tool_name":"Bash", "input":{}}})).await;
    });
    assert!(
        tokio::time::timeout(Duration::from_secs(5), prompt)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(1), answer)
        .await
        .unwrap()
        .unwrap();
    assert!(shared.exited.load(Ordering::SeqCst));
    assert!(process.exit_info().is_some());
    assert!(warnings(&mut events) >= 1);
    tokio::time::timeout(Duration::from_secs(2), session.close())
        .await
        .unwrap();
}

#[tokio::test]
async fn stalled_write_releases_a_held_turn() {
    let (_reader, writer) = tokio::io::duplex(8);
    let process = test_process();
    let steer = MessageId::new();
    let (shared, mut ended, _) = setup_io(
        Some(steer),
        Box::new(writer),
        Some(Arc::downgrade(&process)),
    );
    shared.handle(json!({"type":"system", "subtype":"init"}));
    shared.handle(json!({"type":"user", "uuid":steer.to_string(), "isReplay":true}));
    shared.handle(result("turn"));
    assert!(ended.try_recv().is_err());
    assert!(
        shared
            .write(&json!({"payload":"x".repeat(8192)}))
            .await
            .is_err()
    );
    assert!(ended.await.is_err());
    assert!(process.exit_info().is_some());
}

#[tokio::test]
async fn close_aborts_a_stalled_writer_without_waiting_for_stall() {
    let (_reader, writer) = tokio::io::duplex(8);
    let process = test_process();
    let (shared, ended, _) = setup_io(None, Box::new(writer), Some(Arc::downgrade(&process)));
    let session = test_session(shared.clone(), process.clone());
    let writing =
        tokio::spawn(async move { shared.write(&json!({"text":"x".repeat(8192)})).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::timeout(CLEANUP_TIMEOUT + Duration::from_secs(2), session.close())
        .await
        .unwrap();
    assert!(writing.await.unwrap().is_err());
    assert!(ended.await.is_err());
    assert!(process.exit_info().is_some());
}

#[tokio::test]
async fn cancelling_control_does_not_leave_a_partial_json_line() {
    let (mut reader, writer) = tokio::io::duplex(8);
    let (shared, _, _) = setup_io(None, Box::new(writer), None);
    let first = shared.clone();
    let control = tokio::spawn(async move {
        first
            .control(
                json!({"subtype":"test", "payload":"x".repeat(1024)}),
                REQUEST_TIMEOUT,
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    control.abort();
    let _ = control.await;
    assert!(shared.pending.lock().unwrap().is_empty());
    let second = shared.clone();
    let write = tokio::spawn(async move { second.write(&json!({"type":"second"})).await });
    let mut bytes = Vec::new();
    while bytes.iter().filter(|&&byte| byte == b'\n').count() < 2 {
        let mut chunk = [0; 8];
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&chunk[..n]);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    write.await.unwrap().unwrap();
    let lines: Vec<_> = bytes
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(lines.len(), 2);
    let first: Value = serde_json::from_slice(lines[0]).unwrap();
    let second: Value = serde_json::from_slice(lines[1]).unwrap();
    assert_eq!(first["request"]["payload"].as_str().unwrap().len(), 1024);
    assert_eq!(second["type"], "second");
}

#[tokio::test]
async fn cancelled_accepted_prompt_and_steer_keep_their_ids() {
    let (reader, writer) = tokio::io::duplex(8);
    let (shared, _, _) = setup_io(None, Box::new(writer), None);
    *shared.turn.lock().unwrap() = Turn::default();
    let session = Arc::new(test_session(shared.clone(), test_process()));
    let running = {
        let session = session.clone();
        tokio::spawn(async move { session.prompt(&"x".repeat(256)).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    running.abort();
    let _ = running.await;
    let prompt_id = shared
        .turn
        .lock()
        .unwrap()
        .id
        .clone()
        .expect("accepted prompt remains registered");
    let steer_id = MessageId::new();
    let steer = {
        let session = session.clone();
        tokio::spawn(async move {
            session
                .steer(steer_id, &Prompt::text("y".repeat(256)))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    steer.abort();
    let _ = steer.await;
    assert!(shared.turn.lock().unwrap().steered.contains(&steer_id));
    let mut lines = BufReader::new(reader).lines();
    let first: Value =
        serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    let second: Value =
        serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(first["uuid"], prompt_id);
    assert_eq!(second["uuid"], steer_id.to_string());
    shared.handle(result(&prompt_id));
    assert!(shared.turn.lock().unwrap().waiter.is_none());
}

#[tokio::test]
async fn accepted_prompt_is_not_rolled_back_after_five_seconds_of_progress() {
    let (mut reader, writer) = tokio::io::duplex(8);
    let (shared, _, _) = setup_io(None, Box::new(writer), None);
    *shared.turn.lock().unwrap() = Turn::default();
    let session = Arc::new(test_session(shared.clone(), test_process()));
    let prompt = {
        let session = session.clone();
        tokio::spawn(async move { session.prompt(&"x".repeat(2400)).await })
    };
    let drain = tokio::spawn(async move {
        let mut bytes = Vec::new();
        loop {
            let mut chunk = [0; 8];
            let n = reader.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            if bytes.ends_with(b"\n") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    tokio::time::sleep(Duration::from_millis(5200)).await;
    assert!(!prompt.is_finished());
    let id = shared
        .turn
        .lock()
        .unwrap()
        .id
        .clone()
        .expect("accepted prompt retained");
    assert!(!shared.exited.load(Ordering::SeqCst));
    let frame = drain.await.unwrap();
    assert_eq!(frame["uuid"], id);
    prompt.abort();
}

#[tokio::test]
async fn saturated_queue_waits_for_permission_and_cancel_before_acceptance_is_safe() {
    let (reader, writer) = tokio::io::duplex(8);
    let (shared, _, _) = setup_io(None, Box::new(writer), None);
    *shared.turn.lock().unwrap() = Turn::default();
    let (ack, _) = oneshot::channel();
    shared
        .writer
        .send(WriteCommand::Frame(
            b"{\"first\":\"12345678901234567890\"}\n".to_vec(),
            ack,
        ))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    for _ in 0..32 {
        let (ack, _) = oneshot::channel();
        shared
            .writer
            .try_send(WriteCommand::Frame(b"{}\n".to_vec(), ack))
            .unwrap();
    }
    let session = Arc::new(test_session(shared.clone(), test_process()));
    let prompt = {
        let session = session.clone();
        tokio::spawn(async move { session.prompt("not accepted").await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(shared.turn.lock().unwrap().id.is_none());
    prompt.abort();
    let _ = prompt.await;
    let steer_id = MessageId::new();
    let (turn_tx, _turn_rx) = oneshot::channel();
    shared.turn.lock().unwrap().waiter = Some(turn_tx);
    let steer = {
        let session = session.clone();
        tokio::spawn(
            async move { session.steer(steer_id, &Prompt::text("not accepted")).await },
        )
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    steer.abort();
    let _ = steer.await;
    assert!(!shared.turn.lock().unwrap().steered.contains(&steer_id));
    let answer = {
        let shared = shared.clone();
        tokio::spawn(async move {
            shared.answer(json!({"type":"control_request", "request_id":"permission", "request":{"subtype":"can_use_tool", "tool_name":"Bash", "input":{}}})).await;
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!answer.is_finished());
    let mut lines = BufReader::new(reader).lines();
    for _ in 0..33 {
        lines.next_line().await.unwrap().unwrap();
    }
    let response: Value =
        serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(response["response"]["request_id"], "permission");
    answer.await.unwrap();
    assert!(!shared.exited.load(Ordering::SeqCst));
}

/// A steer whose write fails must leave no claim behind: the hub queues the same
/// message after `session.steer` returns an error (`runtime.rs` `steer_envelope`), so
/// a claim still on the turn would let two paths own one id.
#[tokio::test]
async fn failed_steer_write_leaves_no_claim_on_the_turn() {
    let process = test_process();
    let (shared, ended, mut events) =
        setup_io(None, Box::new(BrokenStdin), Some(Arc::downgrade(&process)));
    let session = test_session(shared.clone(), process.clone());
    let id = MessageId::new();

    assert!(session.steer(id, &Prompt::text("插话")).await.is_err());
    {
        let turn = shared.turn.lock().unwrap();
        assert!(
            !turn.steers.iter().any(|steer| steer.id == id),
            "a failed write must not stay claimed as an unread steer"
        );
        assert!(!turn.steered.contains(&id));
        assert!(
            turn.waiter.is_none(),
            "the failed session must not keep a turn"
        );
    }
    // The queue copy the hub delivers afterwards must be the only owner: even a late
    // echo of the id (the bytes did reach the CLI) is not this session's to report.
    shared.handle(json!({"type":"user", "uuid": id.to_string(), "isReplay":true}));
    let mut reads = 0;
    let mut unread_warnings = 0;
    let mut stdin_warnings = 0;
    while let Ok(event) = events.try_recv() {
        match event.kind {
            SessionEventKind::SteerRead { message_id } if message_id == id => reads += 1,
            SessionEventKind::Warning { message } if message.contains("没有被读取") => {
                unread_warnings += 1
            }
            SessionEventKind::Warning { .. } => stdin_warnings += 1,
            _ => {}
        }
    }
    assert_eq!(
        reads, 0,
        "a message the failed session never read must not be steer_read"
    );
    assert_eq!(
        unread_warnings, 1,
        "the person is told the steer was not read, once"
    );
    assert_eq!(stdin_warnings, 1, "the broken pipe is reported once");
    assert!(ended.await.is_err());
    assert!(shared.exited.load(Ordering::SeqCst));
    assert!(process.exit_info().is_some());
    // The dead session cannot take the same id again: only the queue carries it now.
    let other = MessageId::new();
    assert!(session.steer(other, &Prompt::text("again")).await.is_err());
    assert!(!shared.turn.lock().unwrap().steered.contains(&other));
}

#[tokio::test]
async fn review_plain_failed_interrupt_must_not_end_next_turn() {
    let (shared, mut ended, _) = setup(None);
    let (tx, _rx) = oneshot::channel();
    shared.pending.lock().unwrap().insert("req".into(), tx);
    shared.handle(wire::control_error("req", "failed"));
    assert!(ended.try_recv().is_err());
    shared.handle(result("turn"));
    assert_eq!(ended.await.unwrap(), StopReason::Cancelled);
    let (tx, mut next) = oneshot::channel();
    {
        let mut turn = shared.turn.lock().unwrap();
        turn.id = Some("next".into());
        turn.waiter = Some(tx);
    }
    assert!(next.try_recv().is_err());
    shared.handle(result("next"));
    assert_eq!(next.await.unwrap(), StopReason::Error);
}

