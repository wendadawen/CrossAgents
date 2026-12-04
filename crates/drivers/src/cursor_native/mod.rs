//! `cursor-native`: one `agent -p` process per turn, with Cursor persisting the chat id.
//! Sandboxed and ordinary sessions use the headless CLI. Explicitly unrestricted
//! sessions with MCP servers use the CLI's ACP protocol and per-call permission requests.
//! Session MCP configuration is supplied to the vendor per session.
//!
//! On Windows `agent` is `agent.cmd`, and that runs `cursor-agent.ps1` to choose
//! `node.exe` and `index.js`. A newline cannot be an argument of the batch file, so
//! when that pair is found the turn starts them directly and the prompt stays an
//! argument. A prompt past the command-line limit still goes in a file, and so does
//! a newline when the pair cannot be found. The CLI does not read the prompt from stdin.

mod files;
mod wire;

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use crossagents_core::{
    Agent, AttachmentSupport, Capabilities, CliStatus, CoreError, Driver, DriverKind, DriverSession,
    PermissionPolicy, Prompt, SessionEvent, SessionEventKind, SessionSpec, StopReason, TokenUsage,
    TurnOutcome,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::mpsc;

use crate::acp::{AcpLaunch, AcpOptions, AcpSession};
use crate::launch::{LaunchSpec, Launched, ProcessHandle};
use crate::locate::Cli;
use crate::process::{check_proxy, resolve_egress, system_proxy_env_for};
use crate::stream_turn::{TurnTermination, read_turn_lines};
use files::{ResultUsage, SessionFiles, cli_command, fetch_windows};
use wire::{ChatArgs, Line, Turn};

const PROCESS_TIMEOUT: Duration = Duration::from_secs(30);
/// Cursor CLI can keep stdout pipes open after printing `"type": "result"`; drain briefly
/// for trailing lines, then kill the process tree instead of hanging the turn.
const RESULT_GRACE: Duration = Duration::from_millis(150);
pub const ACP_ID_PREFIX: &str = "cursor-acp:";

pub fn explicitly_unrestricted(agent: &Agent, permission: PermissionPolicy) -> bool {
    permission == PermissionPolicy::Bypass
        && agent
            .config
            .get("permission")
            .and_then(|value| serde_json::from_value::<PermissionPolicy>(value.clone()).ok())
            == Some(PermissionPolicy::Bypass)
}

fn validate_mcp_servers(spec: &SessionSpec) -> Result<(), CoreError> {
    let mut names = std::collections::HashSet::new();
    for server in &spec.mcp_servers {
        if !names.insert(&server.name) {
            return Err(CoreError::Agent(format!(
                "duplicate Cursor session MCP server: {}",
                server.name
            )));
        }
    }
    Ok(())
}

fn validate_platform_permission(
    windows: bool,
    permission: PermissionPolicy,
) -> Result<(), CoreError> {
    if windows && permission != PermissionPolicy::Bypass {
        return Err(CoreError::Agent("Cursor sandbox is supported only on macOS and Linux. To use Cursor on Windows, enable bypass for this agent: it runs without a sandbox or per-action confirmation, and commands run as your user.".into()));
    }
    Ok(())
}

pub struct CursorNativeDriver {
    name: String,
    cli: Cli,
    models: Vec<String>,
}

impl CursorNativeDriver {
    pub fn new(name: impl Into<String>, cli: Cli, models: Vec<String>) -> Self {
        Self {
            name: name.into(),
            cli,
            models,
        }
    }

    fn command(&self, spec: &SessionSpec) -> Result<Vec<String>, CoreError> {
        if let Some(command) = spec.command.clone().filter(|c| !c.is_empty()) {
            return Ok(command);
        }
        self.cli.command().ok_or_else(|| {
            CoreError::Agent(
                self.cli
                    .missing_message(&self.name)
                    .unwrap_or_else(|| format!("the {} CLI is not installed", self.name)),
            )
        })
    }

    async fn open_acp(
        &self,
        protocol_session_id: Option<&str>,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        if !explicitly_unrestricted(&spec.agent, spec.permission) {
            return Err(CoreError::Agent("Cursor ACP requires an explicit unrestricted permission setting. This protocol lacks the equivalent headless sandbox. Start a new session for a different permission mode.".into()));
        }
        let command = self.command(&spec)?;
        let (program, args) = crate::argv::launch_command(&command, vec!["acp".into()])
            .ok_or_else(|| CoreError::Agent("empty Cursor launch command".into()))?;
        let egress = resolve_egress(&spec.env, None, "cursor");
        let extra = check_proxy(&spec.env, Some("api2.cursor.sh"), egress).await?;
        let mut env = system_proxy_env_for(&spec.env);
        env.extend(spec.env);
        env.extend(extra);
        let session = AcpSession::start_reloadable(
            AcpOptions {
                launch: AcpLaunch {
                    program: program.to_string_lossy().into_owned(),
                    args,
                    env,
                    cwd: spec.agent.cwd,
                },
                mcp_servers: spec.mcp_servers,
                permission: spec.permission,
                model: spec.agent.model,
                instructions: spec.instructions,
                events: spec.events,
            },
            spec.permissions,
            protocol_session_id,
            ACP_ID_PREFIX,
        )
        .await?;
        Ok(Box::new(session))
    }
}

#[async_trait]
impl Driver for CursorNativeDriver {
    fn name(&self) -> &str {
        &self.name
    }
    fn kind(&self) -> DriverKind {
        DriverKind::CursorNative
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            interrupt: true,
            // Headless mode discovers MCP tools. Actual per-tool approval uses ACP
            // only in explicitly unrestricted sessions; guarded sessions keep their sandbox.
            mcp: true,
            resume: true,
            set_model: true,
            usage: true,
            // The CLI takes no images or documents as such: files go in the prompt as a
            // path the agent reads with its own Read tool, so what it can see is up to the
            // model the turn runs on. Images and PDFs are therefore accepted rather than
            // refused, and text is inlined or named by path.
            attachments: Some(AttachmentSupport::ALL),
            ..Capabilities::default()
        }
    }
    fn models(&self) -> Vec<String> {
        self.models.clone()
    }
    fn installed(&self) -> bool {
        self.cli.installed()
    }
    async fn cli_status(&self) -> Option<CliStatus> {
        Some(self.cli.status().await)
    }
    async fn probe_cli(&self) {
        let _ = self.cli.version().await;
    }
    fn refresh_cli(&self) {
        self.cli.forget();
    }
    fn cli_places(&self) -> Vec<String> {
        self.cli.searched()
    }

    async fn open(&self, spec: SessionSpec) -> Result<Box<dyn DriverSession>, CoreError> {
        validate_mcp_servers(&spec)?;
        validate_platform_permission(cfg!(windows), spec.permission)?;
        if !spec.mcp_servers.is_empty() && explicitly_unrestricted(&spec.agent, spec.permission) {
            return self.open_acp(None, spec).await;
        }
        let command = self.command(&spec)?;
        let (program, args) = crate::argv::launch_command(&command, vec!["create-chat".into()])
            .ok_or_else(|| CoreError::Agent("empty Cursor launch command".into()))?;
        let egress = resolve_egress(&spec.env, None, "cursor");
        let extra = check_proxy(&spec.env, Some("api2.cursor.sh"), egress).await?;
        let mut process_env = system_proxy_env_for(&spec.env);
        process_env.extend(spec.env.iter().cloned());
        process_env.extend(extra);
        let mut create = cli_command(&program, &args, &spec.agent.cwd, &process_env).await?;
        create
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // spawn_tree also hides the console window on Windows.
        let (mut child, mut tree) = crossagents_core::process::spawn_tree(&mut create)
            .map_err(|e| CoreError::Agent(format!("Cursor create-chat failed: {e}")))?;
        enum CreateChatError {
            Exit(std::process::ExitStatus),
            Other(CoreError),
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stderr_task = tokio::spawn(async move {
            let mut text = Vec::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_end(&mut text).await;
            }
            String::from_utf8_lossy(&text).trim().to_owned()
        });
        // The Cursor CLI prints the chat id but does not exit while its stdout is a pipe (it
        // only exits promptly on a TTY), so take the first non-empty line as the id and then
        // end the whole cmd/powershell/node tree instead of waiting for it to exit.
        let created = tokio::time::timeout(PROCESS_TIMEOUT, async {
            let mut first = None;
            if let Some(stdout) = stdout {
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    match lines.next_line().await {
                        Ok(Some(line)) if line.trim().is_empty() => continue,
                        Ok(Some(line)) => {
                            first = Some(line);
                            break;
                        }
                        Ok(None) => break,
                        Err(e) => {
                            return Err(CreateChatError::Other(CoreError::Agent(format!(
                                "Cursor create-chat returned unreadable output: {e}"
                            ))));
                        }
                    }
                }
            }
            if let Some(line) = first {
                // A CLI that printed an error and already exited still reports failure.
                if let Ok(Some(status)) = child.try_wait()
                    && !status.success()
                {
                    return Err(CreateChatError::Exit(status));
                }
                return Ok(line);
            }
            let status = child.wait().await.map_err(|e| {
                CreateChatError::Other(CoreError::Agent(format!("Cursor create-chat failed: {e}")))
            })?;
            if !status.success() {
                return Err(CreateChatError::Exit(status));
            }
            Ok(String::new())
        })
        .await;
        crate::process::kill_and_reap(&mut child, &mut tree).await;
        let id = match created {
            Ok(Ok(id)) => {
                stderr_task.abort();
                let _ = stderr_task.await;
                id
            }
            Ok(Err(CreateChatError::Exit(status))) => {
                let stderr = stderr_task.await.unwrap_or_default();
                return Err(CoreError::Agent(format!(
                    "Cursor create-chat {status}: {stderr}"
                )));
            }
            Ok(Err(CreateChatError::Other(err))) => {
                stderr_task.abort();
                let _ = stderr_task.await;
                return Err(err);
            }
            Err(_) => {
                stderr_task.abort();
                let _ = stderr_task.await;
                return Err(CoreError::Agent("Cursor create-chat timed out".into()));
            }
        };
        let id = id.trim();
        if id.is_empty() || id.split_whitespace().count() != 1 {
            return Err(CoreError::Agent(
                "Cursor create-chat did not return a chat id".into(),
            ));
        }
        Ok(Box::new(CursorSession::new(id.into(), command, spec)?))
    }

    async fn resume(
        &self,
        session_id: &str,
        spec: SessionSpec,
    ) -> Result<Box<dyn DriverSession>, CoreError> {
        validate_mcp_servers(&spec)?;
        if let Some(protocol_session_id) = session_id.strip_prefix(ACP_ID_PREFIX) {
            if protocol_session_id.is_empty() {
                return Err(CoreError::Agent("invalid Cursor ACP session id".into()));
            }
            return self.open_acp(Some(protocol_session_id), spec).await;
        }
        validate_platform_permission(cfg!(windows), spec.permission)?;
        let command = self.command(&spec)?;
        Ok(Box::new(CursorSession::new(
            session_id.into(),
            command,
            spec,
        )?))
    }
}

struct CursorSession {
    id: String,
    command: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    files: SessionFiles,
    model: Mutex<Option<String>>,
    instructions: Mutex<Option<String>>,
    tokens: Mutex<TokenUsage>,
    /// Context windows the CLI's own model list names (`--list-models`), fetched once.
    windows: Arc<tokio::sync::OnceCell<std::collections::HashMap<String, u64>>>,
    windows_started: AtomicBool,
    bypass: bool,
    events: mpsc::UnboundedSender<SessionEvent>,
    turn: tokio::sync::Mutex<()>,
    running: Mutex<Option<Arc<ProcessHandle>>>,
    cancelled: AtomicBool,
    closed: AtomicBool,
}

impl CursorSession {
    fn new(id: String, command: Vec<String>, spec: SessionSpec) -> Result<Self, CoreError> {
        let files = SessionFiles::new(&spec.mcp_servers)?;
        if files.plugin().is_some() {
            let message = if explicitly_unrestricted(&spec.agent, spec.permission) {
                "This stored Cursor headless session can discover MCP tools but cannot present per-tool approvals. New explicitly unrestricted sessions with MCP servers use Cursor ACP."
            } else if spec.permission == PermissionPolicy::Bypass {
                "Cursor headless mode can discover MCP tools but may reject calls requiring approval. Cursor ACP requires an explicit unrestricted permission setting."
            } else {
                "Cursor headless mode can discover MCP tools but may reject calls requiring approval. Cursor ACP lacks equivalent sandbox protection and requires an explicitly unrestricted session."
            };
            let _ = spec.events.send(
                SessionEventKind::Warning {
                    message: message.into(),
                }
                .into(),
            );
        }
        if spec.permission != PermissionPolicy::Bypass && spec.permissions.is_some() {
            let _ = spec.events.send(SessionEventKind::Warning {
                message: "Cursor headless mode does not support per-action permission callbacks. On macOS and Linux, --sandbox=enabled limits it instead. Cursor sandbox is unavailable on Windows.".into(),
            }.into());
        }
        let _ = spec.events.send(
            SessionEventKind::Started {
                session_id: id.clone(),
            }
            .into(),
        );
        Ok(Self {
            id,
            command,
            cwd: spec.agent.cwd,
            env: spec.env,
            files,
            model: Mutex::new(spec.agent.model.filter(|m| !m.is_empty())),
            instructions: Mutex::new(spec.instructions),
            tokens: Mutex::new(TokenUsage::default()),
            windows: Arc::new(tokio::sync::OnceCell::new()),
            windows_started: AtomicBool::new(false),
            bypass: spec.permission == PermissionPolicy::Bypass,
            events: spec.events,
            turn: tokio::sync::Mutex::new(()),
            running: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        })
    }

    fn emit(&self, kind: SessionEventKind) {
        let _ = self.events.send(kind.into());
    }

    fn prompt_text(&self, prompt: &Prompt) -> Result<String, CoreError> {
        let mut text = match crate::lock_unpoisoned(&self.instructions).take() {
            Some(instructions) => format!("{instructions}\n\n{}", prompt.text),
            None => prompt.text.clone(),
        };
        for attachment in &prompt.attachments {
            text.push_str("\n\n");
            text.push_str(&attachment.reference());
        }
        if crate::argv::prompt_via_file(self.command.first().map(String::as_str), &text) {
            text = self.files.message(&text)?;
            self.emit(SessionEventKind::PromptViaFile);
        }
        Ok(text)
    }

    /// Emit one cumulative `Usage` event from the terminal `result` event's
    /// `usage` object (present in both installed CLI versions). When the CLI
    /// omitted `usage`, emit nothing — no fabrication, no waiting, no polling.
    fn emit_usage(&self, result_usage: Option<&Value>) {
        let Some(usage) = result_usage else {
            return;
        };
        let parsed = ResultUsage::from_value(usage);
        let input = parsed.input_tokens + parsed.cache_read_tokens + parsed.cache_write_tokens;
        let output = parsed.output_tokens;
        let used = input + output;
        // `used` is this turn's input+output; `tokens` is the session cumulative
        // (the hub computes deltas from `tokens.total`). `cached_input` is a
        // subset of `input`, `reasoning_output` a subset of `output`, and `total`
        // is `input + output` — reasoning is not added to `total` again.
        let tokens = {
            let mut totals = crate::lock_unpoisoned(&self.tokens);
            totals.input += input;
            totals.cached_input += parsed.cache_read_tokens;
            totals.cache_write_input += parsed.cache_write_tokens;
            totals.output += output;
            totals.reasoning_output += parsed.reasoning_tokens;
            totals.total += used;
            totals.clone()
        };
        // The result event never says the window: the one the CLI's model list names for this
        // model, else 0 for `auto` and a model nobody states.
        let model = crate::lock_unpoisoned(&self.model).clone();
        let size = model
            .as_deref()
            .and_then(|m| self.windows.get().and_then(|w| w.get(m).copied()))
            .unwrap_or(0);
        self.emit(SessionEventKind::Usage {
            used,
            size,
            cost_usd: None,
            tokens: Some(tokens),
        });
    }

    /// Populates [`Self::windows`] asynchronously so `--list-models` (up to 10s) never
    /// blocks `TurnCompleted`.
    fn maybe_spawn_windows_fetch(&self, env: Vec<(String, String)>) {
        if self.windows.initialized()
            || self
                .windows_started
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        let windows = Arc::clone(&self.windows);
        let command = self.command.clone();
        let cwd = self.cwd.clone();
        tokio::spawn(async move {
            let _ = windows
                .get_or_init(|| fetch_windows(&command, &cwd, &env))
                .await;
        });
    }

    async fn run(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        let _guard = self.turn.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("the session has ended".into()));
        }
        self.cancelled.store(false, Ordering::SeqCst);
        let text = self.prompt_text(prompt)?;
        let model = crate::lock_unpoisoned(&self.model).clone();
        let args = wire::chat_args(&ChatArgs {
            session_id: &self.id,
            cwd: &self.cwd,
            prompt: &text,
            model: model.as_deref(),
            bypass: self.bypass,
            plugin: self.files.plugin(),
        });
        let (program, all_args) = crate::argv::launch_command(&self.command, args)
            .ok_or_else(|| CoreError::Agent("empty Cursor launch command".into()))?;
        let egress = resolve_egress(&self.env, None, "cursor");
        let extra = check_proxy(&self.env, Some("api2.cursor.sh"), egress).await?;
        let mut env = system_proxy_env_for(&self.env);
        env.extend(self.env.iter().cloned());
        env.extend(extra);
        let list_env = env.clone();
        self.emit(SessionEventKind::TurnStarted { turn_id: None });
        let launched = crate::launch::launch(LaunchSpec {
            program,
            args: all_args,
            cwd: self.cwd.clone(),
            env,
            label: "Cursor agent".into(),
            ..LaunchSpec::default()
        })
        .await;
        let Launched {
            stdin,
            stdout,
            stderr,
            process,
        } = match launched {
            Ok(launched) => launched,
            Err(err) => {
                self.emit(SessionEventKind::Error {
                    message: err.to_string(),
                });
                self.emit(SessionEventKind::TurnCompleted {
                    turn_id: None,
                    stop_reason: StopReason::Error,
                });
                return Err(err);
            }
        };
        drop(stdin);
        let process = Arc::new(process);
        *crate::lock_unpoisoned(&self.running) = Some(process.clone());
        // An interrupt may have arrived while launch was awaiting process creation.
        if self.cancelled.load(Ordering::SeqCst) || self.closed.load(Ordering::SeqCst) {
            process.start_kill();
        }
        let mut turn = Turn::for_session(self.id.clone());
        let mut text_lines = Vec::new();
        let killed_after_result = match read_turn_lines(
            stdout,
            &process,
            TurnTermination::KillAfterResult {
                grace: RESULT_GRACE,
            },
            |line| {
                match turn.line(line) {
                    Line::Events(events) => {
                        for event in events {
                            let _ = self.events.send(event);
                        }
                    }
                    Line::Text(text) if text_lines.len() < 20 => text_lines.push(text),
                    _ => {}
                }
                turn.stop_reason.is_some()
            },
        )
        .await
        {
            Ok(killed) => killed,
            Err(err) => {
                text_lines.push(format!("Cursor output: {err}"));
                false
            }
        };
        let exit_wait = if killed_after_result {
            Duration::from_secs(5)
        } else {
            PROCESS_TIMEOUT
        };
        let exit = process.exit_within(exit_wait).await;
        if exit.is_none() {
            process.start_kill();
        }
        *crate::lock_unpoisoned(&self.running) = None;
        let stop_reason = if self.cancelled.load(Ordering::SeqCst) {
            StopReason::Cancelled
        } else if let Some(reason) = turn.stop_reason {
            reason
        } else {
            let what = exit
                .map(|e| e.describe("Cursor agent"))
                .unwrap_or_else(|| "Cursor agent stopped answering".into());
            let message = if text_lines.is_empty() {
                stderr
                    .describe(&format!("{what} before the turn ended"))
                    .await
            } else {
                format!("{what}: {}", text_lines.join("\n"))
            };
            self.emit(SessionEventKind::Error { message });
            StopReason::Error
        };
        // Emit one cumulative Usage event from `result.usage` before signalling
        // the turn is complete, without letting `--list-models` stall TurnCompleted.
        if turn.usage.is_some() && !self.cancelled.load(Ordering::SeqCst) {
            self.maybe_spawn_windows_fetch(list_env);
        }
        self.emit_usage(turn.usage.as_ref());
        let turn_id = turn.request_id;
        self.emit(SessionEventKind::TurnCompleted {
            turn_id: turn_id.clone(),
            stop_reason,
        });
        Ok(TurnOutcome {
            stop_reason,
            turn_id,
        })
    }

    fn stop(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(process) = crate::lock_unpoisoned(&self.running).as_ref() {
            process.start_kill();
        }
    }
}

#[async_trait]
impl DriverSession for CursorSession {
    fn session_id(&self) -> &str {
        &self.id
    }
    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
        self.run(&Prompt::text(text)).await
    }
    async fn prompt_with(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        self.run(prompt).await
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
    async fn set_model(&self, model: Option<&str>, _effort: Option<&str>) -> Result<(), CoreError> {
        if let Some(model) = model {
            *crate::lock_unpoisoned(&self.model) =
                Some(model.into()).filter(|m: &String| !m.is_empty());
        }
        Ok(())
    }
    async fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.stop();
        let _guard = self.turn.lock().await;
        self.files.remove();
    }
}

#[cfg(test)]
mod tests;
