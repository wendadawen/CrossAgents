use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use crossagents_core::{
    AgentCommand, CoreError, DriverSession, EgressPolicy, MessageId, Prompt, SessionEventKind,
    SessionSpec, StopReason, TurnOutcome,
};
use serde_json::json;
use tokio::sync::oneshot;

use super::dialect::StreamJsonHooks;
use super::shared::{PendingSteer, Shared, Turn, WriteCommand, read};
use super::wire::{self, Flavor, Launch, Start};
use super::{
    CLEANUP_TIMEOUT, ENTRYPOINT, LIMITS_EVERY, REPLAY_TIMEOUT, REQUEST_TIMEOUT, WRITER_CLOSE,
    launch_for, new_id, owner_of,
};
use crate::launch::{self, LaunchSpec, Launched, ProcessHandle};
use crate::locate::Cli;
use crate::process::{check_proxy, system_proxy_env_for};

/// Driver runtime bundle shared by spawned and adopted Claude-compatible sessions.
pub(super) struct SessionRuntime {
    pub(super) command: Vec<String>,
    pub(super) cli: Cli,
    pub(super) flavor: Flavor,
    pub(super) hooks: Arc<dyn StreamJsonHooks>,
}

/// A Claude Code session in its own `claude -p` process.
pub struct ClaudeSession {
    pub(super) shared: Arc<Shared>,
    pub(super) process: Arc<ProcessHandle>,
    pub(super) command: Vec<String>,
    pub(super) cli: Cli,
    pub(super) flavor: Flavor,
    pub(super) hooks: Arc<dyn StreamJsonHooks>,
    pub(super) last_limits: Mutex<Option<Instant>>,
    /// The turn a previous hub started, taken over with the process.
    pub(super) adopted: Mutex<Option<oneshot::Receiver<StopReason>>>,
}

/// Turns the compaction flag off when a `/compact` ends, however it ends.
struct CompactingReset<'a>(&'a ClaudeSession);

impl Drop for CompactingReset<'_> {
    fn drop(&mut self) {
        self.0.set_compacting(false);
    }
}

impl ClaudeSession {
    /// What fills the context window, by kind (`get_context_usage`, as `/context` shows
    /// it). Supported by Claude Code and Qoder CLI; CodeBuddy does not know the request.
    /// Best effort.
    async fn refresh_context(&self) {
        if !self.flavor.caps().supports_context_usage
            || self.shared.control_unsupported.load(Ordering::SeqCst)
        {
            return;
        }
        let request = json!({ "subtype": "get_context_usage" });
        if let Ok(answer) = self.shared.control(request, CLEANUP_TIMEOUT).await {
            let context_size = self
                .shared
                .translator
                .lock()
                .expect("translator lock")
                .context_size();
            if let Some(parts) = wire::context_parts_for_window(&answer, context_size) {
                self.shared
                    .emit(SessionEventKind::ContextBreakdown { parts }, Some(&answer));
            }
        }
    }

    /// The CLI accepted a new model: its window is no longer the previous one's.
    fn note_model_switched(&self, model: &str) {
        if self.flavor != Flavor::Claude {
            return;
        }
        self.shared
            .translator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .model_switched(model);
    }

    fn set_compacting(&self, on: bool) {
        self.shared
            .translator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .compacting = on;
    }

    /// The session of a process taken over from a previous hub: past its handshake, with
    /// `turn_running` the turn it is in.
    pub(super) fn adopt(
        launched: Launched,
        session_id: String,
        runtime: SessionRuntime,
        spec: SessionSpec,
        turn_running: bool,
    ) -> Self {
        let SessionRuntime {
            command,
            cli,
            flavor,
            hooks,
        } = runtime;
        let Launched {
            stdin,
            stdout,
            stderr: tail,
            process,
        } = launched;
        let process = Arc::new(process);
        let shared = Shared::new(session_id, stdin, &spec, flavor, &process);
        let adopted = turn_running.then(|| {
            let (tx, rx) = oneshot::channel();
            shared.turn.lock().expect("turn lock").waiter = Some(tx);
            rx
        });
        tokio::spawn(read(shared.clone(), stdout, tail, process.watch()));
        Self {
            shared,
            process,
            command,
            cli,
            flavor,
            hooks,
            last_limits: Mutex::new(None),
            adopted: Mutex::new(adopted),
        }
    }
    pub(super) async fn spawn(
        runtime: SessionRuntime,
        launch: Launch,
        start: Start,
        spec: SessionSpec,
    ) -> Result<Self, CoreError> {
        let SessionRuntime {
            command,
            cli,
            flavor,
            hooks,
        } = runtime;
        let (program, extra) = command.split_first().ok_or_else(|| {
            CoreError::Agent(format!("empty {} launch command", flavor.program()))
        })?;
        let program = PathBuf::from(program);
        let caps = flavor.caps();
        if let Start::Resume(from) | Start::Fork { from, .. } = &start {
            hooks.adopt_transcript(from, &spec.agent.cwd, &spec.env);
        }
        let session_id = match &start {
            Start::New(id) | Start::Resume(id) | Start::Fork { id, .. } => id.clone(),
        };
        let mut args = extra.to_vec();
        args.extend(wire::args(&launch, &start, flavor));
        let mut env = Vec::new();
        if caps.expose_qoder_token_usage {
            // Without this, Qoder CLI zeroes out every token count in stream-json.
            env.push(("QODER_EXPOSE_TOKEN_USAGE".to_owned(), "1".to_owned()));
        }
        if caps.use_claude_checkpoint_env {
            env.push((
                "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING".to_owned(),
                "1".to_owned(),
            ));
            // Names the sessions' origin in Claude Code's transcripts (usage by origin).
            env.push(("CLAUDE_CODE_ENTRYPOINT".to_owned(), ENTRYPOINT.to_owned()));
        }
        env.push(("DISABLE_AUTOUPDATER".to_owned(), "1".to_owned()));
        env.extend(system_proxy_env_for(&spec.env));
        env.extend(spec.env.iter().cloned());
        // The account's egress policy travels in this environment (set by the hub, which
        // knows the account); `launch` drops it before the CLI starts.
        let egress = EgressPolicy::from_env(&spec.env)
            .unwrap_or_else(|| EgressPolicy::default_for_provider(flavor.program()));
        // A CLI pointed at a dead proxy starts fine and then cannot reach its API; the
        // turn would stall instead of saying why. Fail here, where the proxy can be named.
        let api_host = flavor.api_host(&spec.env);
        // `allow_direct` may exempt a host the proxy cannot reach but a direct connection
        // can; `proxy_only` never does, so the account is not exposed.
        env.extend(check_proxy(&spec.env, Some(&api_host), egress).await?);
        let env_remove = hooks.prepare_env(&mut env);
        let launched = launch::launch(LaunchSpec {
            program,
            args,
            // Claude Code works in its own working directory.
            cwd: spec.agent.cwd.clone(),
            env,
            env_remove,
            owner: Some(owner_of(flavor, &session_id)),
            label: format!("{} session {session_id}", flavor.program()),
        })
        .await?;
        let Launched {
            stdin,
            stdout,
            stderr: tail,
            process,
        } = launched;
        let process = Arc::new(process);
        let shared = Shared::new(session_id.clone(), stdin, &spec, flavor, &process);
        let replayed = (caps.replays_on_resume && matches!(start, Start::Resume(_))).then(|| {
            let (tx, rx) = oneshot::channel();
            *shared.replay.lock().expect("replay lock") = Some(tx);
            rx
        });
        tokio::spawn(read(shared.clone(), stdout, tail.clone(), process.watch()));
        if let Err(err) = shared
            .control(json!({ "subtype": "initialize" }), caps.init_timeout)
            .await
        {
            let silent_no_control = caps.tolerate_silent_init
                && !shared.exited.load(Ordering::SeqCst)
                && err.to_string().contains("no answer");
            if silent_no_control {
                shared.control_unsupported.store(true, Ordering::SeqCst);
                tracing::debug!(
                    %session_id,
                    "{} stayed running without answering initialize; continuing without control protocol",
                    flavor.program()
                );
            } else {
                shared.closing.store(true, Ordering::SeqCst);
                process.start_kill();
                return Err(CoreError::Agent(
                    tail.describe(&format!("{} did not start ({err})", flavor.program()))
                        .await,
                ));
            }
        }
        if let Some(replayed) = replayed
            && tokio::time::timeout(REPLAY_TIMEOUT, replayed)
                .await
                .is_err()
        {
            // Nothing to replay, or no `result` after it: go on without waiting.
            shared.replay.lock().expect("replay lock").take();
            tracing::debug!("{session_id}: no history replay seen after initialize");
        }
        shared.emit(SessionEventKind::Started { session_id }, None);
        Ok(Self {
            shared,
            process,
            command,
            cli,
            flavor,
            hooks,
            last_limits: Mutex::new(None),
            adopted: Mutex::new(None),
        })
    }

    pub(super) fn fork_command(&self, spec: &SessionSpec) -> Vec<String> {
        let resolved = super::command_for(&self.cli, spec);
        if spec.command.is_none() && resolved.is_empty() {
            self.command.clone()
        } else {
            resolved
        }
    }

    fn check_open(&self) -> Result<(), CoreError> {
        if self.shared.closing.load(Ordering::SeqCst) {
            return Err(CoreError::Conflict(format!(
                "session {} is closed",
                self.shared.session_id
            )));
        }
        if self.shared.exited.load(Ordering::SeqCst) {
            return Err(CoreError::Agent(format!("{} exited", self.shared.program)));
        }
        Ok(())
    }

    fn turn_running(&self) -> bool {
        self.shared.turn.lock().expect("turn lock").waiter.is_some()
    }

    pub(super) async fn close(&self) {
        {
            let _gate = self.shared.writer_gate.lock().expect("writer gate");
            self.shared.closing.store(true, Ordering::SeqCst);
        }
        // Let queued frames drain briefly, then drop the pipe even if the CLI is stuck.
        let task = self
            .shared
            .writer_task
            .lock()
            .expect("writer task lock")
            .take();
        if let Some(mut task) = task {
            let drained = tokio::time::timeout(WRITER_CLOSE, async {
                let _ = self.shared.writer.send(WriteCommand::Close).await;
                let _ = (&mut task).await;
            })
            .await
            .is_ok();
            if !drained {
                task.abort();
                let _ = task.await;
                self.shared.ended();
                self.process.start_kill();
                self.shared.emit(
                    SessionEventKind::Warning {
                        message: format!(
                            "{} stdin did not drain during close",
                            self.shared.program
                        ),
                    },
                    None,
                );
            }
        }
        if self.process.exit_within(CLEANUP_TIMEOUT).await.is_none() {
            self.process.start_kill();
            let _ = self.process.exit_within(CLEANUP_TIMEOUT).await;
        }
    }

    /// Reads every limit and the plan, at most once a minute. Best effort.
    async fn refresh_limits(&self) {
        if self.shared.control_unsupported.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut last = self.last_limits.lock().expect("limits lock");
            if last.is_some_and(|at| at.elapsed() < LIMITS_EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let qoder_usage = self.flavor.caps().qoder_usage_protocol;
        let request = if qoder_usage {
            json!({ "subtype": "get_usage_info" })
        } else {
            json!({ "subtype": "get_usage", "skip_behaviors": true })
        };
        if let Ok(usage) = self.shared.control(request, CLEANUP_TIMEOUT).await {
            let limits = if qoder_usage {
                wire::qoder_usage_limits(&usage)
            } else {
                wire::usage_limits(&usage)
            };
            if let Some(limits) = limits {
                self.shared
                    .emit(SessionEventKind::RateLimits { limits }, Some(&usage));
            }
        }
    }
}

#[async_trait]
impl DriverSession for ClaudeSession {
    fn session_id(&self) -> &str {
        &self.shared.session_id
    }

    fn commands(&self) -> Option<Vec<AgentCommand>> {
        self.shared.commands.lock().expect("commands lock").clone()
    }

    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
        self.prompt_with(&Prompt::text(text)).await
    }

    /// Files go as content blocks.
    async fn prompt_with(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        self.check_open()?;
        let uuid = new_id();
        let (tx, rx) = oneshot::channel();
        let message =
            wire::user_message(&self.shared.session_id, &uuid, wire::user_content(prompt));
        let permit = self.shared.reserve_write().await?;
        let done = {
            let _gate = self.shared.writer_gate.lock().expect("writer gate");
            self.shared.check_writable()?;
            let mut turn = self.shared.turn.lock().expect("turn lock");
            if turn.waiter.is_some() {
                return Err(CoreError::Conflict("a turn is already running".into()));
            }
            *turn = Turn {
                id: Some(uuid.clone()),
                waiter: Some(tx),
                ..Turn::default()
            };
            self.shared.emit(
                SessionEventKind::TurnStarted {
                    turn_id: Some(uuid.clone()),
                },
                None,
            );
            self.shared.enqueue(permit, &message)
        };
        self.shared.wait_written(done).await?;
        let stop_reason = rx.await.map_err(|_| {
            CoreError::Agent(
                "the turn ended without a result (session closed or claude exited)".into(),
            )
        })?;
        self.refresh_limits().await;
        self.refresh_context().await;
        Ok(TurnOutcome {
            stop_reason,
            turn_id: Some(uuid),
        })
    }

    /// Writes the message into the running turn's stdin, naming it with the hub's message
    /// id. No new turn, and no waiter: the running `prompt_with` still awaits its result.
    async fn steer(&self, message_id: MessageId, prompt: &Prompt) -> Result<(), CoreError> {
        self.check_open()?;
        let snippet: String = prompt
            .text
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(40)
            .collect();
        let message = wire::user_message(
            &self.shared.session_id,
            &message_id.to_string(),
            wire::user_content(prompt),
        );
        let permit = self.shared.reserve_write().await?;
        let done = {
            let _gate = self.shared.writer_gate.lock().expect("writer gate");
            self.shared.check_writable()?;
            let mut turn = self.shared.turn.lock().expect("turn lock");
            if turn.waiter.is_none() {
                return Err(CoreError::Conflict("no turn is running".into()));
            }
            turn.steers.push(PendingSteer {
                id: message_id,
                snippet,
            });
            turn.steered.push(message_id);
            self.shared.enqueue(permit, &message)
        };
        self.shared.wait_written(done).await
    }

    async fn interrupt(&self) -> Result<(), CoreError> {
        let id = new_id();
        {
            let mut turn = self.shared.turn.lock().expect("turn lock");
            if turn.waiter.is_none() {
                return Ok(());
            }
            turn.interrupted = true;
            // A second interruption abandons a separate steer whose result is still
            // outstanding. The first prompt's stop reason remains authoritative.
            if turn.prompt_done {
                self.shared.finish_turn(&mut turn, StopReason::Cancelled);
            }
            if !turn.steers.is_empty() {
                turn.interrupt_requests.push(id.clone());
            }
        }
        if self.shared.control_unsupported.load(Ordering::SeqCst) {
            self.process.start_kill();
            return Ok(());
        }
        let _ = self
            .shared
            .control_with_id(json!({ "subtype": "interrupt" }), CLEANUP_TIMEOUT, id)
            .await;
        // The turn may have ended meanwhile, or the process is gone.
        Ok(())
    }

    async fn suspend(&self) -> Result<(), CoreError> {
        if self.turn_running() {
            return Err(CoreError::Conflict(
                "cannot suspend while a turn runs".into(),
            ));
        }
        self.close().await;
        Ok(())
    }

    async fn fork(
        &self,
        at_turn: Option<&str>,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        let at = match at_turn {
            None => None,
            Some(turn) => Some(
                self.shared
                    .turn_ends
                    .lock()
                    .expect("turn_ends lock")
                    .get(turn)
                    .cloned()
                    // Turns are known only from this process's own output.
                    .ok_or_else(|| CoreError::NotFound {
                        kind: "turn",
                        id: turn.to_owned(),
                    })?,
            ),
        };
        let id = new_id();
        let start = match self.hooks.fork_transcript(
            &self.shared.session_id,
            &id,
            at.as_deref(),
            &spec.agent.cwd,
            &spec.env,
        )? {
            Some(start) => start,
            None => Start::Fork {
                from: self.shared.session_id.clone(),
                id,
                at,
            },
        };
        let runtime = SessionRuntime {
            command: self.fork_command(&spec),
            cli: self.cli.clone(),
            flavor: self.flavor,
            hooks: self.hooks.clone(),
        };
        let session = ClaudeSession::spawn(runtime, launch_for(&spec), start, spec).await?;
        Ok(Box::new(session))
    }

    async fn set_model(&self, model: Option<&str>, effort: Option<&str>) -> Result<(), CoreError> {
        self.check_open()?;
        if self.shared.control_unsupported.load(Ordering::SeqCst) {
            return Err(CoreError::Agent(
                "当前 Qoder CLI 版本不支持会话内切换模型，请新建会话或在 Agent 设置中修改模型"
                    .into(),
            ));
        }
        if self.flavor.caps().combined_set_model_effort {
            if let Some(model) = model {
                let mut request = json!({ "subtype": "set_model", "model": model });
                if let Some(effort) = effort {
                    request["reasoning_effort"] = json!(effort);
                }
                self.shared.control(request, REQUEST_TIMEOUT).await?;
                self.note_model_switched(model);
                return Ok(());
            }
            if let Some(effort) = effort {
                self.shared
                    .control(wire::set_effort(self.flavor, effort), REQUEST_TIMEOUT)
                    .await?;
            }
            return Ok(());
        }
        if let Some(model) = model {
            self.shared
                .control(
                    json!({ "subtype": "set_model", "model": model }),
                    REQUEST_TIMEOUT,
                )
                .await?;
            self.note_model_switched(model);
        }
        if let Some(effort) = effort.filter(|e| !e.is_empty()) {
            self.shared
                .control(wire::set_effort(self.flavor, effort), REQUEST_TIMEOUT)
                .await?;
        }
        Ok(())
    }

    async fn compact(&self) -> Result<(), CoreError> {
        // CodeBuddy streams the summary like a reply; it is not one.
        self.set_compacting(true);
        // Reset even when this future is dropped: a flag left on hides every later reply.
        let _reset = CompactingReset(self);
        let outcome = self.prompt("/compact").await;
        match outcome?.stop_reason {
            StopReason::Error => Err(CoreError::Agent("compaction failed".into())),
            _ => Ok(()),
        }
    }

    async fn shutdown(&self) {
        let _ = self.interrupt().await;
        self.close().await;
    }

    fn outlives_hub(&self) -> bool {
        self.process.outlives_hub()
    }

    async fn adopted_turn(&self) -> Option<Result<TurnOutcome, CoreError>> {
        let rx = self.adopted.lock().expect("adopted lock").take()?;
        let result = rx.await.map_err(|_| {
            CoreError::Agent(format!(
                "the turn ended without a result ({} exited)",
                self.shared.program
            ))
        });
        if result.is_ok() {
            self.refresh_limits().await;
            self.refresh_context().await;
        }
        Some(result.map(|stop_reason| TurnOutcome {
            stop_reason,
            turn_id: None,
        }))
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::SeqCst);
    }
}
