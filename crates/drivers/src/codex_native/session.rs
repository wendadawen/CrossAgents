use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossagents_core::{
    CoreError, DriverSession, MessageId, Prompt, SessionEventKind, SessionSpec, TurnOutcome,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::router::{ThreadSink, TurnState, steer_write};
use super::server::AppServer;
use super::wire::{self, TurnEnd, method};
use super::{CLEANUP_TIMEOUT, REQUEST_TIMEOUT, settings_for, speed_of};

/// A Codex thread.
pub(super) struct CodexSession {
    server: Arc<AppServer>,
    thread_id: String,
    pub(super) sink: Arc<ThreadSink>,
    /// Model, effort and speed for the next turns, from `set_model` and `set_speed` (and
    /// `config.effort`, `config.speed`).
    next: Mutex<NextTurn>,
    closed: AtomicBool,
    /// The turn a previous hub started, taken over with the process.
    adopted: Mutex<Option<oneshot::Receiver<TurnEnd>>>,
    /// `adopted_turn` is waiting for that turn.
    adopted_waiting: AtomicBool,
}

/// What the next `turn/start` asks for beyond the prompt.
struct NextTurn {
    model: Option<String>,
    effort: Option<String>,
    /// `None`: the thread never had a speed tier, nothing is sent. `Some(None)`: it had one
    /// and the person went back to the standard speed, which `turn/start` must say once.
    speed: Option<Option<String>>,
}

impl CodexSession {
    pub(super) fn attach(
        server: Arc<AppServer>,
        thread_id: String,
        spec: &SessionSpec,
        response: &Value,
    ) -> Self {
        let session = Self::new(server, thread_id, spec, None);
        session.sink.emit(
            SessionEventKind::Started {
                session_id: session.thread_id.clone(),
            },
            response.get("thread"),
        );
        session
    }

    /// The session of a thread in a process taken over from a previous hub.
    pub(super) fn adopt(
        server: Arc<AppServer>,
        thread_id: String,
        spec: &SessionSpec,
        turn_running: bool,
    ) -> Self {
        let _ = spec.events.send(
            SessionEventKind::ToolScopeStarted {
                session_id: thread_id.clone(),
                turn_scoped: false,
            }
            .into(),
        );
        let (tx, rx) = oneshot::channel();
        let waiter = turn_running.then_some(tx);
        let session = Self::new(server, thread_id, spec, waiter);
        *crate::lock_unpoisoned(&session.sink.requests) = None;
        if turn_running {
            *crate::lock_unpoisoned(&session.adopted) = Some(rx);
        }
        session
    }

    fn new(
        server: Arc<AppServer>,
        thread_id: String,
        spec: &SessionSpec,
        waiter: Option<oneshot::Sender<TurnEnd>>,
    ) -> Self {
        let sink = Arc::new(ThreadSink {
            events: spec.events.clone(),
            permission: spec.permission,
            permissions: spec.permissions.clone(),
            requests: Mutex::new(Some(0)),
            usage_base: Mutex::new(None),
            turn: Mutex::new(TurnState {
                adopting: waiter.is_some(),
                waiter,
                ..TurnState::default()
            }),
        });
        // After the waiter is in place: what arrived for the thread meanwhile may end it.
        server.router.insert(&thread_id, sink.clone());
        let effort = spec
            .agent
            .config
            .get("effort")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Self {
            server,
            thread_id,
            sink,
            next: Mutex::new(NextTurn {
                model: None,
                effort,
                speed: speed_of(&spec.agent.config).map(Some),
            }),
            closed: AtomicBool::new(false),
            adopted: Mutex::new(None),
            adopted_waiting: AtomicBool::new(false),
        }
    }

    fn check_open(&self) -> Result<(), CoreError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(CoreError::Conflict(format!(
                "session {} is closed",
                self.thread_id
            )));
        }
        if self.server.router.exited.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("codex app-server exited".into()));
        }
        Ok(())
    }

    fn turn_running(&self) -> bool {
        let turn = self.sink.turn();
        turn.active.is_some() || turn.waiter.is_some()
    }

    async fn send_interrupt(&self, turn_id: &str) -> Result<(), CoreError> {
        let request = self.server.request(
            method::TURN_INTERRUPT,
            json!({ "threadId": self.thread_id, "turnId": turn_id }),
        );
        match tokio::time::timeout(CLEANUP_TIMEOUT, request).await {
            Ok(result) => result.map(|_| ()),
            Err(_) => Ok(()), // the turn ended meanwhile
        }
    }

    /// Stops listening to the thread; it stays in Codex's store.
    async fn release(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if !self.server.router.exited.load(Ordering::SeqCst) {
            let request = self.server.request(
                method::THREAD_UNSUBSCRIBE,
                json!({ "threadId": self.thread_id }),
            );
            let _ = tokio::time::timeout(CLEANUP_TIMEOUT, request).await;
        }
        self.sink.end_turn();
        self.server.router.remove(&self.thread_id, &self.sink);
    }
}

impl Drop for CodexSession {
    fn drop(&mut self) {
        self.server.router.remove(&self.thread_id, &self.sink);
    }
}

#[async_trait]
impl DriverSession for CodexSession {
    fn session_id(&self) -> &str {
        &self.thread_id
    }

    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
        self.prompt_with(&Prompt::text(text)).await
    }

    /// Images go as `localImage` input items.
    async fn prompt_with(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        self.check_open()?;
        let (tx, rx) = oneshot::channel();
        {
            let mut turn = self.sink.turn();
            if turn.active.is_some() || turn.waiter.is_some() {
                // Codex would merge this input into the running turn; the hub queues.
                return Err(CoreError::Conflict("a turn is already running".into()));
            }
            *turn = TurnState {
                waiter: Some(tx),
                ..TurnState::default()
            };
        }
        let params = {
            let next = crate::lock_unpoisoned(&self.next);
            wire::turn_start(
                &self.thread_id,
                prompt,
                next.model.as_deref(),
                next.effort.as_deref(),
                next.speed.as_ref().map(Option::as_deref),
            )
        };
        let response = match self.server.request(method::TURN_START, params).await {
            Ok(response) => response,
            Err(err) => {
                self.sink.end_turn();
                return Err(err);
            }
        };
        if let Some(id) = wire::turn_started_id(&response) {
            let interrupt = {
                let mut turn = self.sink.turn();
                // Unless the turn already finished.
                if turn.waiter.is_some() {
                    if let Some(end) = turn.pending_ends.remove(id) {
                        turn.active = None;
                        turn.steers.clear();
                        if let Some(waiter) = turn.waiter.take() {
                            let _ = waiter.send(end);
                        }
                    } else {
                        turn.active = Some(id.to_owned());
                        turn.start_confirmed = true;
                    }
                    turn.pending_ends.clear();
                }
                turn.waiter.is_some() && std::mem::take(&mut turn.interrupt_requested)
            };
            if interrupt {
                self.send_interrupt(id).await?;
            }
        } else {
            self.sink.end_turn();
            return Err(CoreError::OutcomeUnknown(
                "Codex did not report a turn id".into(),
            ));
        }
        let end = rx.await.map_err(|_| {
            CoreError::Agent(
                "the turn ended without a result (session closed or app-server exited)".into(),
            )
        })?;
        self.refresh_limits().await;
        Ok(TurnOutcome {
            stop_reason: wire::stop_reason(&end.status),
            turn_id: Some(end.turn_id),
        })
    }

    /// `turn/steer` into the running turn. `expectedTurnId` makes Codex refuse a message
    /// meant for a turn that already ended, which the hub then queues.
    async fn steer(&self, message_id: MessageId, prompt: &Prompt) -> Result<(), CoreError> {
        self.check_open()?;
        let turn_id = {
            let mut turn = self.sink.turn();
            // The turn's id comes from `turn/started`; without it Codex cannot be told
            // which turn is meant, so the message waits for the next one.
            let Some(turn_id) = turn.active.clone().filter(|_| turn.waiter.is_some()) else {
                return Err(CoreError::Conflict("no turn is running".into()));
            };
            turn.steers.push(message_id);
            turn_id
        };
        let params = wire::turn_steer(&self.thread_id, prompt, &turn_id);
        // A timeout here is not a refusal: the write may have reached Codex, and if it did a
        // resend would make the model read the message twice. Only an answer from Codex
        // proves the steer is not in.
        match steer_write(
            REQUEST_TIMEOUT,
            self.server
                .peer
                .request::<_, Value>(method::TURN_STEER, params),
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(failure) => {
                self.sink.steer_failed(message_id, &failure);
                Err(failure.into_error())
            }
        }
    }

    async fn interrupt(&self) -> Result<(), CoreError> {
        let active = {
            let mut turn = self.sink.turn();
            if turn.active.is_none() && turn.waiter.is_some() {
                turn.interrupt_requested = true;
            }
            turn.active.clone()
        };
        match active {
            Some(turn_id) => self.send_interrupt(&turn_id).await,
            None => {
                // A turn taken over from a previous hub whose id never showed: Codex cannot
                // be asked to stop it, so stop waiting for it.
                if self.adopted_waiting.load(Ordering::SeqCst) {
                    let waiter = self.sink.turn().waiter.take();
                    if let Some(waiter) = waiter {
                        let _ = waiter.send(TurnEnd {
                            turn_id: String::new(),
                            status: "interrupted".into(),
                        });
                    }
                }
                Ok(())
            }
        }
    }

    async fn suspend(&self) -> Result<(), CoreError> {
        if self.turn_running() {
            return Err(CoreError::Conflict(
                "cannot suspend while a turn runs".into(),
            ));
        }
        self.release().await;
        Ok(())
    }

    async fn fork(
        &self,
        at_turn: Option<&str>,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        self.check_open()?;
        // The fork lives in this process: its history is in this account's CODEX_HOME.
        let settings = settings_for(&spec);
        let response = self
            .server
            .request(
                method::THREAD_FORK,
                wire::thread_fork(
                    &self.thread_id,
                    at_turn,
                    &settings,
                    spec.instructions.as_deref(),
                ),
            )
            .await?;
        let thread_id = wire::thread_id_of(&response)
            .ok_or_else(|| CoreError::Agent("thread/fork returned no thread id".into()))?
            .to_owned();
        let session = CodexSession::attach(self.server.clone(), thread_id, &spec, &response);
        *crate::lock_unpoisoned(&session.sink.requests) = None;
        Ok(Box::new(session))
    }

    async fn rollback(&self, before_turn: &str, revert_files: bool) -> Result<(), CoreError> {
        if revert_files {
            return Err(CoreError::Unsupported(
                "codex-native cannot undo file changes when rolling back".into(),
            ));
        }
        self.check_open()?;
        if self.turn_running() {
            return Err(CoreError::Conflict(
                "cannot roll back while a turn runs".into(),
            ));
        }
        self.server
            .request(
                method::THREAD_REVERT,
                json!({ "threadId": self.thread_id, "beforeTurnId": before_turn }),
            )
            .await
            .map(|_| ())
    }

    async fn set_model(&self, model: Option<&str>, effort: Option<&str>) -> Result<(), CoreError> {
        let mut next = crate::lock_unpoisoned(&self.next);
        if let Some(model) = model {
            next.model = Some(model.to_owned()).filter(|m| !m.is_empty());
        }
        if let Some(effort) = effort {
            next.effort = Some(effort.to_owned()).filter(|e| !e.is_empty());
        }
        Ok(())
    }

    async fn set_speed(&self, speed: Option<&str>) -> Result<(), CoreError> {
        let mut next = crate::lock_unpoisoned(&self.next);
        let speed = speed.map(str::trim).filter(|s| !s.is_empty());
        next.speed = match (speed, &next.speed) {
            (Some(tier), _) => Some(Some(tier.to_owned())),
            // Back to the standard speed: only a thread that had a tier needs to be told.
            (None, Some(_)) => Some(None),
            (None, None) => None,
        };
        Ok(())
    }

    async fn compact(&self) -> Result<(), CoreError> {
        self.check_open()?;
        self.server
            .request(
                method::THREAD_COMPACT,
                json!({ "threadId": self.thread_id }),
            )
            .await
            .map(|_| ())
    }

    async fn shutdown(&self) {
        let _ = self.interrupt().await;
        self.release().await;
    }

    fn outlives_hub(&self) -> bool {
        self.server.process.outlives_hub()
    }

    async fn adopted_turn(&self) -> Option<Result<TurnOutcome, CoreError>> {
        let rx = crate::lock_unpoisoned(&self.adopted).take()?;
        self.adopted_waiting.store(true, Ordering::SeqCst);
        let result = match rx.await {
            Ok(end) => {
                self.refresh_limits().await;
                Ok(TurnOutcome {
                    stop_reason: wire::stop_reason(&end.status),
                    turn_id: (!end.turn_id.is_empty()).then_some(end.turn_id),
                })
            }
            Err(_) => Err(CoreError::Agent(
                "the turn ended without a result (codex app-server exited)".into(),
            )),
        };
        self.adopted_waiting.store(false, Ordering::SeqCst);
        Some(result)
    }
}

impl CodexSession {
    /// Reads every limit and the reset credits (per-call updates carry only the limit in
    /// use) and reports them. Best effort: an older Codex without the call is fine.
    async fn refresh_limits(&self) {
        let request = self.server.request(method::RATE_LIMITS_READ, json!({}));
        if let Ok(Ok(result)) = tokio::time::timeout(CLEANUP_TIMEOUT, request).await
            && let Some(limits) = wire::rate_limits_read(&result)
        {
            self.sink
                .emit(SessionEventKind::RateLimits { limits }, Some(&result));
        }
    }
}
