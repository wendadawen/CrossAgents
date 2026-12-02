use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossagents_core::{
    AgentCommand, CoreError, MessageId, PermissionHandler, PermissionPolicy, SessionEvent,
    SessionEventKind, SessionSpec, StopReason,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::new_id;
use super::wire::{self, Flavor, Translator};
use crate::launch::{BoxRead, BoxWrite, ExitWatch, ProcessHandle};
use crate::process::StderrTail;

/// What the reader task and the session share.
pub(super) struct Shared {
    pub(super) session_id: String,
    pub(super) writer: mpsc::Sender<WriteCommand>,
    pub(super) writer_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub(super) writer_gate: Mutex<()>,
    pub(super) pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    pub(super) turn: Mutex<Turn>,
    pub(super) translator: Mutex<Translator>,
    /// The CLI's own slash commands and skills, from its `system`/`init` message.
    pub(super) commands: Mutex<Option<Vec<AgentCommand>>>,
    /// The last assistant message of each finished turn, by the turn's user message uuid:
    /// where a fork "up to and including this turn" cuts.
    pub(super) turn_ends: Mutex<HashMap<String, String>>,
    pub(super) events: mpsc::UnboundedSender<SessionEvent>,
    pub(super) permission: PermissionPolicy,
    pub(super) permissions: Option<Arc<dyn PermissionHandler>>,
    pub(super) exited: AtomicBool,
    /// We are stopping the process: its exit is not a failure.
    pub(super) closing: AtomicBool,
    /// `qodercli >= 1.1.101` silently ignores `control_request` in headless stream-json.
    pub(super) control_unsupported: AtomicBool,
    /// The CLI's name, for messages.
    pub(super) program: &'static str,
    pub(super) flavor: Flavor,
    /// Set while a resumed CodeBuddy session replays its history, which it does after
    /// `initialize`: old messages and a `result` closing them, which would otherwise end
    /// the first real turn. Taken (and sent) at that `result`.
    pub(super) replay: Mutex<Option<oneshot::Sender<()>>>,
    /// Steers whose own turn may still report a `result` after the hub turn they belonged
    /// to ended. Such a result ends that steer's turn, never the next one (`user_message_uuid`
    /// names it).
    pub(super) stale_steers: Mutex<Vec<MessageId>>,
}

#[derive(Debug)]
pub(super) enum WriteCommand {
    Frame(Vec<u8>, oneshot::Sender<Result<(), String>>),
    Close,
}

struct PendingRequest<'a> {
    pub(super) shared: &'a Shared,
    pub(super) id: &'a str,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        self.shared
            .pending
            .lock()
            .expect("pending lock")
            .remove(self.id);
    }
}

#[derive(Default)]
pub(super) struct Turn {
    /// The running turn's user message uuid.
    pub(super) id: Option<String>,
    pub(super) waiter: Option<oneshot::Sender<StopReason>>,
    pub(super) interrupted: bool,
    pub(super) last_assistant: Option<String>,
    /// Messages put into this turn with `steer` that the model has not read yet.
    pub(super) steers: Vec<PendingSteer>,
    /// Every message steered into this turn, read or not: a `result` names the message
    /// whose turn it ends with `user_message_uuid`.
    pub(super) steered: Vec<MessageId>,
    /// The prompt's own result arrived.
    pub(super) prompt_done: bool,
    /// The CLI opened a turn of its own for steered messages (a `system/init` while they
    /// waited): its result ends this turn, not the next one.
    pub(super) separate_steer_turn: bool,
    /// Steers whose own turn reported its `result`.
    pub(super) steer_results: Vec<MessageId>,
    /// The prompt's result, kept until that separate turn has reported.
    pub(super) held_stop: Option<StopReason>,
    /// The interrupt left the unread steers queued (`still_queued`): they will still be
    /// read, so the turn waits for them like a late message.
    pub(super) keep_queued: bool,
    /// Interrupt requests whose answers can preserve this turn's unread steers.
    pub(super) interrupt_requests: Vec<String>,
}

/// A message written into the running turn, waiting for the model to read it.
pub(super) struct PendingSteer {
    pub(super) id: MessageId,
    /// Its opening words, for a warning when it never gets read.
    pub(super) snippet: String,
}

pub(super) fn interrupt_kept_queued(answer: &Result<Value, String>) -> bool {
    answer.as_ref().is_ok_and(|answer| {
        answer
            .get("still_queued")
            .and_then(Value::as_array)
            .is_some_and(|queued| !queued.is_empty())
    })
}

impl Shared {
    pub(super) fn new(
        session_id: String,
        stdin: BoxWrite,
        spec: &SessionSpec,
        flavor: Flavor,
        process: &Arc<ProcessHandle>,
    ) -> Arc<Self> {
        let (writer, queue) = mpsc::channel(32);
        let shared = Arc::new(Self {
            session_id,
            writer,
            writer_task: Mutex::new(None),
            writer_gate: Mutex::new(()),
            pending: Mutex::default(),
            turn: Mutex::default(),
            translator: Mutex::new(Translator::with_known_windows(
                flavor,
                spec.agent.model.clone(),
                spec.context_windows.clone(),
            )),
            commands: Mutex::default(),
            turn_ends: Mutex::default(),
            events: spec.events.clone(),
            permission: spec.permission,
            permissions: spec.permissions.clone(),
            exited: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            control_unsupported: AtomicBool::new(false),
            program: flavor.program(),
            flavor,
            replay: Mutex::default(),
            stale_steers: Mutex::default(),
        });
        shared.start_writer(
            stdin,
            queue,
            Some(Arc::downgrade(process)),
            crate::host::STDIN_STALL,
        );
        shared
    }

    pub(super) fn start_writer(
        self: &Arc<Self>,
        mut stdin: BoxWrite,
        mut queue: mpsc::Receiver<WriteCommand>,
        process: Option<std::sync::Weak<ProcessHandle>>,
        stall: Duration,
    ) {
        let shared = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            while let Some(command) = queue.recv().await {
                let WriteCommand::Frame(line, ack) = command else {
                    break;
                };
                let result = crate::host::write_progress(&mut *stdin, &line, stall).await;
                match result {
                    Ok(()) => {
                        let _ = ack.send(Ok(()));
                    }
                    Err(failure) => {
                        let error = failure.to_string();
                        // Drop the pipe before notifying anyone: no later frame may use it.
                        drop(stdin);
                        if let Some(shared) = shared.upgrade() {
                            shared.ended();
                            shared.emit(
                                SessionEventKind::Warning {
                                    message: format!("{} stdin failed: {error}", shared.program),
                                },
                                None,
                            );
                        }
                        if let Some(process) = process.and_then(|p| p.upgrade()) {
                            process.start_kill();
                        }
                        let _ = ack.send(Err(error));
                        return;
                    }
                }
            }
        });
        *self.writer_task.lock().expect("writer task lock") = Some(task);
    }

    pub(super) fn emit(&self, kind: SessionEventKind, raw: Option<&Value>) {
        let _ = self.events.send(SessionEvent {
            kind,
            raw: raw.cloned(),
        });
    }

    pub(super) async fn write(&self, message: &Value) -> Result<(), CoreError> {
        let permit = self.reserve_write().await?;
        let done = {
            let _gate = self.writer_gate.lock().expect("writer gate");
            self.check_writable()?;
            self.enqueue(permit, message)
        };
        self.wait_written(done).await
    }

    pub(super) fn check_writable(&self) -> Result<(), CoreError> {
        if self.exited.load(Ordering::SeqCst) || self.closing.load(Ordering::SeqCst) {
            Err(CoreError::Agent(format!("{} is not running", self.program)))
        } else {
            Ok(())
        }
    }

    pub(super) async fn reserve_write(&self) -> Result<mpsc::Permit<'_, WriteCommand>, CoreError> {
        self.check_writable()?;
        self.writer
            .reserve()
            .await
            .map_err(|_| CoreError::Agent(format!("{} writer stopped", self.program)))
    }

    pub(super) fn enqueue(
        &self,
        permit: mpsc::Permit<'_, WriteCommand>,
        message: &Value,
    ) -> oneshot::Receiver<Result<(), String>> {
        let mut line = message.to_string();
        line.push('\n');
        let (ack, done) = oneshot::channel();
        permit.send(WriteCommand::Frame(line.into_bytes(), ack));
        done
    }

    pub(super) async fn wait_written(
        &self,
        done: oneshot::Receiver<Result<(), String>>,
    ) -> Result<(), CoreError> {
        match done.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(CoreError::Agent(format!(
                "cannot write to {}: {error}",
                self.program
            ))),
            Err(_) => Err(CoreError::Agent(format!(
                "cannot write to {}: writer stopped",
                self.program
            ))),
        }
    }

    pub(super) async fn control(&self, request: Value, timeout: Duration) -> Result<Value, CoreError> {
        self.control_with_id(request, timeout, new_id()).await
    }

    pub(super) async fn control_with_id(
        &self,
        request: Value,
        timeout: Duration,
        id: String,
    ) -> Result<Value, CoreError> {
        let subtype = request["subtype"].as_str().unwrap_or("request").to_owned();
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .expect("pending lock")
            .insert(id.clone(), tx);
        let _pending = PendingRequest {
            shared: self,
            id: &id,
        };
        if let Err(err) = self.write(&wire::control_request(&id, request)).await {
            self.pending.lock().expect("pending lock").remove(&id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(error))) => Err(CoreError::Agent(format!("{subtype}: {error}"))),
            Ok(Err(_)) => Err(CoreError::Agent(format!(
                "{subtype}: {} exited",
                self.program
            ))),
            Err(_) => {
                self.pending.lock().expect("pending lock").remove(&id);
                Err(CoreError::Agent(format!("{subtype}: no answer")))
            }
        }
    }

    /// Says these steers were not read, and remembers them: the CLI may still run them,
    /// and their results must not end a later turn.
    pub(super) fn warn_unread(&self, unread: Vec<PendingSteer>) {
        if unread.is_empty() {
            return;
        }
        let mut stale = self.stale_steers.lock().expect("stale lock");
        for steer in &unread {
            self.emit(
                SessionEventKind::Warning {
                    message: format!("这条插话没有被读取：「{}」", steer.snippet),
                },
                None,
            );
            if !stale.contains(&steer.id) {
                stale.push(steer.id);
            }
        }
        if stale.len() > 16 {
            let extra = stale.len() - 16;
            stale.drain(..extra);
        }
    }

    /// Ends the running turn. A message still unread was not read: say so, and do not
    /// claim otherwise. Its own turn may still report later (an interrupted turn keeps its
    /// queued messages), so its id is remembered as stale.
    pub(super) fn finish_turn(&self, turn: &mut Turn, stop: StopReason) {
        let stop = turn.held_stop.take().unwrap_or(stop);
        let unread: Vec<PendingSteer> = std::mem::take(&mut turn.steers);
        self.warn_unread(unread);
        let mut stale = self.stale_steers.lock().expect("stale lock");
        if turn.separate_steer_turn {
            for id in &turn.steered {
                if !turn.steer_results.contains(id) && !stale.contains(id) {
                    stale.push(*id);
                }
            }
        }
        if stale.len() > 16 {
            let extra = stale.len() - 16;
            stale.drain(..extra);
        }
        drop(stale);
        if let (Some(id), Some(last)) = (turn.id.take(), turn.last_assistant.take()) {
            self.turn_ends
                .lock()
                .expect("turn_ends lock")
                .insert(id, last);
        }
        if let Some(waiter) = turn.waiter.take() {
            let _ = waiter.send(stop);
        }
        *turn = Turn::default();
    }

    /// The process ended: wake everyone waiting on it.
    pub(super) fn ended(&self) -> bool {
        self.exited.store(true, Ordering::SeqCst);
        self.pending.lock().expect("pending lock").clear();
        let unread = {
            let mut turn = self.turn.lock().expect("turn lock");
            let unread: Vec<PendingSteer> = std::mem::take(&mut turn.steers);
            *turn = Turn::default();
            unread
        };
        // The process is gone: these were never read. Say so rather than mark them read.
        for steer in unread {
            self.emit(
                SessionEventKind::Warning {
                    message: format!("这条插话没有被读取：「{}」", steer.snippet),
                },
                None,
            );
        }
        self.stale_steers.lock().expect("stale lock").clear();
        !self.closing.load(Ordering::SeqCst)
    }
}

pub(super) async fn read(shared: Arc<Shared>, stdout: BoxRead, tail: StderrTail, exit: ExitWatch) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        match serde_json::from_str::<Value>(&line) {
            Ok(message) => shared.handle(message),
            Err(_) => tracing::debug!(target: "crossagents::agent_stdout", "{line}"),
        }
    }
    if shared.ended() {
        let info = exit.within(Duration::from_secs(2)).await;
        let what = match info {
            Some(info) => info.describe(shared.program),
            None => format!("{} exited", shared.program),
        };
        let message = tail.describe(&what).await;
        shared.emit(
            SessionEventKind::Exited {
                message,
                cause: info.map(|i| i.cause),
                code: info.and_then(|i| i.code),
            },
            None,
        );
    }
}
