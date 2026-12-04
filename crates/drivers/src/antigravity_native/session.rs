use crossagents_core::driver::{DriverKind, DriverToolEvent, DriverToolIdentity, DriverTurnRef};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, RefusalEvidence, SuccessEvidence, ToolLifecycle, ToolOutcome, UnknownEvidence,
};

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    AttachmentSupport, CoreError, DriverSession, OutputStream, PermissionPolicy, Prompt,
    SessionEvent, SessionEventKind, SessionSpec, StopReason, ToolDetail, TurnOutcome,
};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc};

use super::resolve_model_effort;
use super::usage::{UsageTracker, tool_detail, tool_kind, tool_title};
use super::wire::{self, Event, Step};
use crate::launch::{BoxWrite, LaunchSpec, Launched, ProcessHandle};
use crate::process::{StderrTail, check_proxy, resolve_egress, system_proxy_env_for};

pub(super) const ATTACHMENTS: AttachmentSupport = AttachmentSupport {
    image: true,
    pdf: false,
    text: true,
};

/// How long the process gets to exit once its output has ended.
const EXIT_TIMEOUT: Duration = Duration::from_secs(30);

/// The live CLI process of a session.
pub(super) struct Live {
    pub(super) stdin: BoxWrite,
    lines: mpsc::UnboundedReceiver<String>,
    pub(super) process: Arc<ProcessHandle>,
    stderr: StderrTail,
}

/// Clears `running` however a turn returns or is dropped.
struct RunningGuard<'a>(&'a AntigravitySession);

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        *crate::lock_unpoisoned(&self.0.running) = None;
    }
}

pub(super) struct AntigravitySession {
    id: String,
    /// The CLI's conversation id, once it has said it.
    pub(super) conversation: Mutex<Option<String>>,
    started: AtomicBool,
    pub(super) command: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) env: Vec<(String, String)>,
    /// The Hub's collaboration server and this session's credentials.
    collab: Option<super::mcp::CollabMcp>,
    model: Mutex<Option<String>>,
    effort: Mutex<Option<String>>,
    /// Shared catalog from `agy models`, used to avoid passing unsupported `--effort`.
    listed: Arc<Mutex<Vec<String>>>,
    pub(super) permission: PermissionPolicy,
    pub(super) instructions: Mutex<Option<String>>,
    usage: Mutex<UsageTracker>,
    /// Tool calls already announced, so a `DONE` step updates instead of adding another.
    tools: Mutex<HashSet<String>>,
    pub(super) events: mpsc::UnboundedSender<SessionEvent>,
    turn: tokio::sync::Mutex<()>,
    pub(super) child: tokio::sync::Mutex<Option<Live>>,
    pub(super) running: Mutex<Option<Arc<ProcessHandle>>>,
    pub(super) cancelled: AtomicBool,
    pub(super) interrupt_image: Notify,
    pub(super) closed: AtomicBool,
}

impl AntigravitySession {
    pub(super) fn new(
        id: String,
        command: Vec<String>,
        spec: SessionSpec,
        resume: Option<String>,
        listed: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        if spec.permissions.is_some() {
            let _ = spec.events.send(
                SessionEventKind::Warning {
                    message: "Antigravity CLI headless has no per-action approval channel: the session's permission policy decides for the whole run (bypass runs --dangerously-skip-permissions, guard accepts edits, deny keeps the default mode where everything that asks is refused).".into(),
                }
                .into(),
            );
        }
        let (collab, unmounted) = super::mcp::split_servers(&spec.mcp_servers);
        if !unmounted.is_empty() {
            let _ = spec.events.send(
                SessionEventKind::Warning {
                    message: super::mcp::unmounted_warning(&unmounted),
                }
                .into(),
            );
        }
        let started = resume.is_some();
        if let Some(id) = &resume {
            let _ = spec.events.send(
                SessionEventKind::Started {
                    session_id: id.clone(),
                }
                .into(),
            );
        }
        let initial_effort = spec
            .agent
            .config
            .get("effort")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_owned);
        Self {
            id,
            conversation: Mutex::new(resume),
            started: AtomicBool::new(started),
            command,
            cwd: spec.agent.cwd,
            env: spec.env,
            collab,
            model: Mutex::new(spec.agent.model.filter(|m| !m.is_empty())),
            effort: Mutex::new(initial_effort),
            listed,
            permission: spec.permission,
            instructions: Mutex::new(spec.instructions),
            usage: Mutex::new(UsageTracker::new(started)),
            tools: Mutex::new(HashSet::new()),
            events: spec.events,
            turn: tokio::sync::Mutex::new(()),
            child: tokio::sync::Mutex::new(None),
            running: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            interrupt_image: Notify::new(),
            closed: AtomicBool::new(false),
        }
    }

    fn emit(&self, kind: SessionEventKind) {
        let _ = self.events.send(kind.into());
    }

    /// The headless message includes the opening instructions once and references to text files.
    fn prompt_text(&self, prompt: &Prompt) -> String {
        let mut text = match crate::lock_unpoisoned(&self.instructions).take() {
            Some(instructions) => format!("{instructions}\n\n{}", prompt.text),
            None => prompt.text.clone(),
        };
        for attachment in &prompt.attachments {
            text.push_str("\n\n");
            text.push_str(&attachment.reference());
        }
        text
    }

    /// Remembers the CLI's conversation id, reporting it as the session's once.
    pub(super) fn remember(&self, id: &str) {
        if id.is_empty() {
            return;
        }
        let mut conversation = crate::lock_unpoisoned(&self.conversation);
        if conversation.as_deref() == Some(id) {
            return;
        }
        let resumed = conversation.is_some();
        *conversation = Some(id.to_owned());
        drop(conversation);
        if resumed {
            self.emit(SessionEventKind::Warning {
                message: format!(
                    "Antigravity CLI reported conversation {id}, not {}; resuming this session may fail",
                    self.id
                ),
            });
            return;
        }
        if !self.started.swap(true, Ordering::SeqCst) {
            self.emit(SessionEventKind::Started {
                session_id: id.to_owned(),
            });
        }
    }

    /// Model and effort flags after resolving conflicts with effort-suffixed slugs and
    /// per-model support.
    pub(super) fn effective_model_and_effort(&self) -> (Option<String>, Option<String>) {
        let model = crate::lock_unpoisoned(&self.model).clone();
        let effort = crate::lock_unpoisoned(&self.effort).clone();
        let listed = crate::lock_unpoisoned(&self.listed);
        resolve_model_effort(model.as_deref(), effort.as_deref(), &listed)
    }

    /// The arguments a process is started with; the conversation id makes a restarted
    /// process carry on where the last one stopped.
    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "--input-format".to_owned(),
            "stream-json".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
        ];
        if let Some(id) = crate::lock_unpoisoned(&self.conversation)
            .clone()
            .filter(|id| !id.is_empty())
        {
            args.push("--conversation".into());
            args.push(id);
        }
        let (model, effort) = self.effective_model_and_effort();
        if let Some(model) = model {
            args.push("--model".into());
            args.push(model);
        }
        if let Some(effort) = effort {
            args.push("--effort".into());
            args.push(effort);
        }
        match self.permission {
            PermissionPolicy::Bypass => args.push("--dangerously-skip-permissions".into()),
            PermissionPolicy::Guard => {
                args.push("--mode".into());
                args.push("accept-edits".into());
            }
            // The default mode asks, and headless refuses what it cannot ask: the turn goes
            // on without the tool.
            PermissionPolicy::Deny => {}
        }
        args
    }

    /// Environment for a headless or ACP process. When this session carries the
    /// collaboration server, the global config gains that server with no
    /// credentials, and this process receives the credentials so its MCP
    /// children inherit them.
    pub(super) async fn launch_env(&self) -> Result<Vec<(String, String)>, CoreError> {
        let egress = resolve_egress(&self.env, None, "antigravity");
        let extra =
            check_proxy(&self.env, Some("daily-cloudcode-pa.googleapis.com"), egress).await?;
        let mut env = system_proxy_env_for(&self.env);
        env.extend(self.env.iter().cloned());
        env.extend(extra);
        env.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));
        super::mcp::clear_session_env(&mut env);
        let Some(collab) = &self.collab else {
            return Ok(env);
        };
        let path = super::mcp::config_path(&env).map_err(CoreError::Agent)?;
        let command = collab.command.clone();
        let args = collab.args.clone();
        let registered =
            tokio::task::spawn_blocking(move || super::mcp::register(&path, &command, &args))
                .await
                .map_err(|err| {
                    CoreError::Agent(format!("MCP registration was interrupted: {err}"))
                })?;
        match registered {
            Ok(()) => super::mcp::apply_session_env(&mut env, &collab.env),
            Err(err) => self.emit(SessionEventKind::Warning {
                message: format!("未能登记 CrossAgents MCP 到 agy 的全局配置（{err}）。本次会话的协作工具不会出现。"),
            }),
        }
        Ok(env)
    }

    /// Starts the process when there is none.
    async fn ensure(&self) -> Result<(), CoreError> {
        let mut child = self.child.lock().await;
        if child.is_some() {
            return Ok(());
        }
        let args = self.args();
        let (program, all_args) = crate::argv::launch_command(&self.command, args)
            .ok_or_else(|| CoreError::Agent("empty Antigravity launch command".into()))?;
        let env = self.launch_env().await?;
        let launched = crate::launch::launch(LaunchSpec {
            program,
            args: all_args,
            cwd: self.cwd.clone(),
            env,
            label: "Antigravity CLI".into(),
            ..LaunchSpec::default()
        })
        .await?;
        let Launched {
            stdin,
            stdout,
            stderr,
            process,
        } = launched;
        let (lines_tx, lines) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut lines_in = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines_in.next_line().await {
                if lines_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let process = Arc::new(process);
        *crate::lock_unpoisoned(&self.running) = Some(process.clone());
        *child = Some(Live {
            stdin,
            lines,
            process,
            stderr,
        });
        Ok(())
    }

    /// One answer fragment, or `None` for steps that say nothing.
    fn on_step(&self, step: &Step) {
        let expected = crate::lock_unpoisoned(&self.conversation).clone();
        if let Some(id) = &step.conversation_id {
            self.remember(id);
        }
        if let Some(usage) = step.usage
            && let Some((used, tokens)) = crate::lock_unpoisoned(&self.usage).on_step(usage)
        {
            self.emit(SessionEventKind::Usage {
                used,
                // agy never says its window.
                size: 0,
                cost_usd: None,
                tokens: Some(tokens),
            });
        }
        if step.is_answer() {
            if let Some(delta) = step.text_delta.as_deref().filter(|d| !d.is_empty()) {
                self.emit(SessionEventKind::Output {
                    stream: OutputStream::Text,
                    text: delta.to_owned(),
                });
            }
            return;
        }
        if !step.is_tool() {
            return;
        }
        let session_id = step.conversation_id.clone().or_else(|| expected.clone());
        let identity = DriverToolIdentity {
            session_id,
            turn: if step
                .conversation_id
                .as_ref()
                .zip(expected.as_ref())
                .is_none_or(|(reported, expected)| reported == expected)
            {
                DriverTurnRef::SerialPrompt
            } else {
                DriverTurnRef::Unknown
            },
            request_id: None,
            call_id: step.step_index.map(|index| index.to_string()),
        };
        let info = step.tool_info.as_ref();
        let name = step
            .tool_name
            .clone()
            .or_else(|| info.and_then(|i| i.name.clone()))
            .unwrap_or_else(|| "tool".to_owned());
        let kind = tool_kind(&name);
        let title = tool_title(&name, info);
        let detail = tool_detail(&name, step);
        let driver = DriverKind::AntigravityNative;
        let exit_code = (name == "run_command")
            .then(|| info.and_then(|info| info.exit_code))
            .flatten();
        let lifecycle = if step.running() {
            ToolLifecycle::Running
        } else {
            let outcome = if step.state != "DONE" {
                ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorUnrecognizedOutcome { driver },
                }
            } else if info.and_then(|i| i.error_type.as_deref()) == Some("PERMISSION_DENIED") {
                ToolOutcome::Refused {
                    evidence: RefusalEvidence::VendorDeclined { driver },
                }
            } else if let Some(code) = exit_code.and_then(std::num::NonZeroI32::new) {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorExit { driver, code },
                }
            } else if info.and_then(|i| i.error.as_ref()).is_some() {
                ToolOutcome::Failed {
                    evidence: FailureEvidence::VendorFailed { driver },
                }
            } else if exit_code == Some(0) {
                ToolOutcome::Succeeded {
                    evidence: SuccessEvidence::VendorExitZero { driver },
                }
            } else {
                ToolOutcome::Unknown {
                    evidence: UnknownEvidence::VendorMissingOutcome { driver },
                }
            };
            ToolLifecycle::Terminal { outcome }
        };
        let started = step.running()
            && identity.call_id.as_ref().is_some_and(|id| {
                identity.session_id.is_some()
                    && identity.turn == DriverTurnRef::SerialPrompt
                    && crate::lock_unpoisoned(&self.tools).insert(id.clone())
            });
        let event = if started || (step.running() && identity.call_id.is_none()) {
            DriverToolEvent::Started {
                title,
                kind: Some(kind.to_owned()),
                lifecycle,
            }
        } else {
            DriverToolEvent::Updated {
                title: Some(title),
                lifecycle: Some(lifecycle),
            }
        };
        self.emit(identity.observe(event));
        if detail != ToolDetail::default() {
            self.emit(identity.observe(DriverToolEvent::DetailSnapshot { detail }));
        }
    }

    /// The `result` event: the conversation, the answer when it never streamed, and the
    /// session's cumulative token counts.
    fn on_result(&self, result: &wire::Result) {
        if let Some(id) = &result.conversation_id {
            self.remember(id);
        }
        if let Some(usage) = result.usage {
            let (used, tokens) = crate::lock_unpoisoned(&self.usage).on_result(usage);
            self.emit(SessionEventKind::Usage {
                used,
                // agy never says its window.
                size: 0,
                cost_usd: None,
                tokens: Some(tokens),
            });
        }
    }

    async fn run(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        let _guard = self.turn.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("the session has ended".into()));
        }
        self.cancelled.store(false, Ordering::SeqCst);
        crate::lock_unpoisoned(&self.tools).clear();
        crate::lock_unpoisoned(&self.usage).start_turn();
        if prompt
            .attachments
            .iter()
            .any(|attachment| attachment.is_image())
        {
            return self.run_image_turn(prompt).await;
        }
        let text = self.prompt_text(prompt);
        let running_guard = RunningGuard(self);
        if let Err(err) = self.ensure().await {
            self.emit(SessionEventKind::Error {
                message: err.to_string(),
            });
            self.emit(SessionEventKind::TurnCompleted {
                turn_id: None,
                stop_reason: StopReason::Error,
            });
            return Err(err);
        }
        self.emit(SessionEventKind::TurnStarted { turn_id: None });
        let message = format!(
            "{}\n",
            json!({ "event": "user", "message": { "content": text } })
        );
        let mut live = {
            let mut child = self.child.lock().await;
            child
                .take()
                .ok_or_else(|| CoreError::Agent("Antigravity CLI is not running".into()))?
        };
        *crate::lock_unpoisoned(&self.running) = Some(live.process.clone());
        if let Err(err) = live.stdin.write_all(message.as_bytes()).await {
            self.emit(SessionEventKind::Error {
                message: format!("cannot send the turn to Antigravity CLI: {err}"),
            });
            drop(live);
            drop(running_guard);
            self.emit(SessionEventKind::TurnCompleted {
                turn_id: None,
                stop_reason: StopReason::Error,
            });
            return Ok(TurnOutcome {
                stop_reason: StopReason::Error,
                turn_id: None,
            });
        }
        let _ = live.stdin.flush().await;
        let mut saw_result = false;
        let mut ended = false;
        let mut stop: Option<StopReason> = None;
        let mut streamed = false;
        loop {
            let Some(line) = live.lines.recv().await else {
                ended = true;
                break;
            };
            match wire::parse(&line) {
                Some(Event::Init(init)) => {
                    if let Some(id) = &init.conversation_id {
                        self.remember(id);
                    }
                }
                Some(Event::Step(step)) => {
                    if step.is_answer() && step.text_delta.as_deref().is_some_and(|d| !d.is_empty())
                    {
                        streamed = true;
                    }
                    self.on_step(&step);
                }
                Some(Event::Result(result)) => {
                    saw_result = true;
                    self.on_result(&result);
                    if !streamed && !result.response.is_empty() {
                        self.emit(SessionEventKind::Output {
                            stream: OutputStream::Text,
                            text: result.response.clone(),
                        });
                    }
                    stop = Some(self.stop_reason(&result));
                    break;
                }
                _ => {}
            }
        }
        if !saw_result && !self.cancelled.load(Ordering::SeqCst) {
            let exit = live.process.exit_within(EXIT_TIMEOUT).await;
            let what = exit
                .map(|exit| exit.describe("Antigravity CLI"))
                .unwrap_or_else(|| "Antigravity CLI stopped answering".into());
            let message = live
                .stderr
                .describe(&format!("{what} before the turn ended"))
                .await;
            self.emit(SessionEventKind::Error { message });
            ended = true;
            stop = Some(StopReason::Error);
        }
        let stop_reason = stop.unwrap_or(StopReason::Cancelled);
        // A CLI that ended the run itself (a failed sign-in, say) leaves a dead process
        // behind: the next turn starts a new one, resuming the conversation by id.
        if !ended
            && !self.cancelled.load(Ordering::SeqCst)
            && !self.closed.load(Ordering::SeqCst)
            && !live.lines.is_closed()
            && live.process.exit_info().is_none()
        {
            *self.child.lock().await = Some(live);
        }
        drop(running_guard);
        self.emit(SessionEventKind::TurnCompleted {
            turn_id: None,
            stop_reason,
        });
        Ok(TurnOutcome {
            stop_reason,
            turn_id: None,
        })
    }

    fn stop_reason(&self, result: &wire::Result) -> StopReason {
        if self.cancelled.load(Ordering::SeqCst) {
            return StopReason::Cancelled;
        }
        match result.status.as_str() {
            "SUCCESS" => StopReason::EndTurn,
            "CANCELED" | "INTERRUPTED" => StopReason::Cancelled,
            _ => {
                let message = result
                    .error
                    .clone()
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "Antigravity CLI ended the turn as {}",
                            if result.status.is_empty() {
                                "unknown"
                            } else {
                                &result.status
                            }
                        )
                    });
                self.emit(SessionEventKind::Error { message });
                StopReason::Error
            }
        }
    }

    fn stop(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.interrupt_image.notify_waiters();
        if let Some(process) = crate::lock_unpoisoned(&self.running).as_ref() {
            process.start_kill();
        }
    }

    #[cfg(test)]
    pub(super) async fn install_broken_stdin_for_test(&self) {
        let (read, write) = tokio::io::duplex(64);
        drop(read);
        let (_lines_tx, lines) = mpsc::unbounded_channel();
        let (exit_tx, exit_rx) = tokio::sync::watch::channel(None);
        struct NoopKiller(tokio::sync::watch::Sender<Option<crate::launch::ExitInfo>>);
        impl crate::launch::Killer for NoopKiller {
            fn kill(&self) {
                let _ = self
                    .0
                    .send(Some(crate::launch::ExitInfo::from_code(None, true)));
            }
        }
        let process = Arc::new(ProcessHandle::new(
            None,
            None,
            exit_rx,
            Arc::new(NoopKiller(exit_tx)),
        ));
        *self.child.lock().await = Some(Live {
            stdin: Box::new(write),
            lines,
            process,
            stderr: StderrTail::default(),
        });
    }
}

#[async_trait]
impl DriverSession for AntigravitySession {
    fn session_id(&self) -> &str {
        &self.id
    }

    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
        self.run(&Prompt::text(text)).await
    }

    async fn prompt_with(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        self.run(prompt).await
    }

    fn attachment_support(&self) -> Option<AttachmentSupport> {
        Some(ATTACHMENTS)
    }

    async fn interrupt(&self) -> Result<(), CoreError> {
        self.stop();
        Ok(())
    }

    async fn suspend(&self) -> Result<(), CoreError> {
        if self.turn.try_lock().is_err() {
            return Err(CoreError::Agent("a turn is running".into()));
        }
        Ok(())
    }

    async fn set_model(&self, model: Option<&str>, effort: Option<&str>) -> Result<(), CoreError> {
        if let Some(model) = model {
            *crate::lock_unpoisoned(&self.model) =
                Some(model.to_owned()).filter(|m: &String| !m.is_empty());
        }
        if let Some(effort) = effort {
            *crate::lock_unpoisoned(&self.effort) =
                Some(effort.to_owned()).filter(|e: &String| !e.is_empty());
        }
        // The flags are read when the process starts, so the next turn starts a new one.
        // Between turns nothing runs; the conversation is resumed by id.
        let mut child = self.child.lock().await;
        if let Some(live) = child.take() {
            live.process.start_kill();
        }
        Ok(())
    }

    async fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.stop();
        let _guard = self.turn.lock().await;
        *self.child.lock().await = None;
    }
}
