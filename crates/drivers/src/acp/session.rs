use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_core::{
    AttachmentKind, AttachmentSupport, CoreError, DriverSession, McpServerSpec, PermissionHandler,
    PermissionPolicy, Prompt, SessionEvent, SessionEventKind, StopReason, TurnOutcome,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use super::events::ClientHandler;
use super::wire::{
    CancelNotification, ClientCapabilities, ContentBlock, EnvVariable, Implementation,
    InitializeRequest, InitializeResponse, McpServerStdio, NewSessionRequest, NewSessionResponse,
    PROTOCOL_VERSION, PromptRequest, PromptResponse, ResumeSessionRequest, ResumeSessionResponse,
    SessionMode, SetSessionConfigOptionRequest, SetSessionModeRequest, find_select_option,
    is_effort_option, method, split_effort_suffix,
};
use super::{AcpOptions, ImageTurnOptions};
use crate::jsonrpc::{RpcError, RpcPeer};
use crate::process::resolve_program;

const INIT_TIMEOUT: Duration = Duration::from_secs(180);

pub struct AcpSession {
    peer: RpcPeer,
    session_id: String,
    published_id: String,
    reloadable: bool,
    turn: Mutex<()>,
    model_options: Mutex<Vec<Value>>,
    process: crate::launch::ProcessHandle,
    pending_instructions: Mutex<Option<String>>,
    events: mpsc::UnboundedSender<SessionEvent>,
    /// Set before we kill the process, so its exit is not reported as a failure.
    shutting_down: Arc<AtomicBool>,
    session_closed: AtomicBool,
    reader_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// What the agent said it takes at `initialize`.
    attachments: AttachmentSupport,
    can_close: bool,
    pub agent_info: Option<Implementation>,
}

/// A driver that persists ACP sessions can reload the same vendor session. The
/// hub-facing prefix distinguishes it from that driver's other session protocol.
struct Reloadable<'a> {
    id: Option<&'a str>,
    prefix: &'static str,
}

fn emit(events: &mpsc::UnboundedSender<SessionEvent>, kind: SessionEventKind) {
    let _ = events.send(kind.into());
}

impl AcpSession {
    /// Spawns the agent, performs the ACP handshake and opens a session.
    pub async fn start(opts: AcpOptions) -> Result<Self, CoreError> {
        Self::start_inner(opts, None, None, None).await
    }

    pub(crate) async fn start_with_permissions(
        opts: AcpOptions,
        permissions: Option<Arc<dyn PermissionHandler>>,
    ) -> Result<Self, CoreError> {
        Self::start_inner(opts, permissions, None, None).await
    }

    pub(crate) async fn start_reloadable(
        opts: AcpOptions,
        permissions: Option<Arc<dyn PermissionHandler>>,
        id: Option<&str>,
        prefix: &'static str,
    ) -> Result<Self, CoreError> {
        Self::start_inner(opts, permissions, None, Some(Reloadable { id, prefix })).await
    }

    /// Opens the ACP side of an Antigravity conversation for an image turn.
    pub(crate) async fn start_for_image(
        opts: AcpOptions,
        image: ImageTurnOptions,
    ) -> Result<Self, CoreError> {
        Self::start_inner(opts, None, Some(image), None).await
    }

    async fn start_inner(
        opts: AcpOptions,
        permissions: Option<Arc<dyn PermissionHandler>>,
        image: Option<ImageTurnOptions>,
        reloadable: Option<Reloadable<'_>>,
    ) -> Result<Self, CoreError> {
        let AcpOptions {
            launch,
            mcp_servers,
            permission,
            model,
            instructions,
            events,
        } = opts;

        let launched = crate::launch::launch(crate::launch::LaunchSpec {
            program: resolve_program(&launch.program),
            args: launch.args.clone(),
            env: launch.env.clone(),
            cwd: launch.cwd.clone(),
            owner: None,
            label: launch.program.clone(),
            ..crate::launch::LaunchSpec::default()
        })
        .await?;
        let crate::launch::Launched {
            stdin,
            stdout,
            stderr: tail,
            process,
        } = launched;

        let handler = Arc::new(ClientHandler {
            events: events.clone(),
            permission,
            permissions,
            once_only: reloadable.is_some(),
            session_id: Default::default(),
        });
        let (peer, reader) = RpcPeer::spawn(stdout, stdin, handler.clone());

        let shutting_down = Arc::new(AtomicBool::new(false));
        let watch_exit = image.is_none();
        let reader_task = tokio::spawn({
            let events = events.clone();
            let tail = tail.clone();
            let shutting_down = shutting_down.clone();
            let exit = process.watch();
            async move {
                let _ = reader.await;
                if watch_exit && !shutting_down.load(Ordering::SeqCst) {
                    let info = exit.within(Duration::from_secs(2)).await;
                    let what = match info {
                        Some(info) => info.describe("agent process"),
                        None => "agent process exited".to_owned(),
                    };
                    let message = tail.describe(&what).await;
                    emit(
                        &events,
                        SessionEventKind::Exited {
                            message,
                            cause: info.map(|i| i.cause),
                            code: info.and_then(|i| i.code),
                        },
                    );
                }
            }
        });

        let handshake = async {
            let init: InitializeResponse = peer
                .request(
                    method::INITIALIZE,
                    InitializeRequest {
                        protocol_version: PROTOCOL_VERSION,
                        client_capabilities: ClientCapabilities::default(),
                        client_info: Implementation {
                            name: "crossagents".into(),
                            version: env!("CARGO_PKG_VERSION").into(),
                        },
                    },
                )
                .await?;
            if image.is_some() && !init.agent_capabilities.prompt_capabilities.image {
                return Err(RpcError::new(
                    crate::jsonrpc::INVALID_PARAMS,
                    "this Antigravity CLI does not support ACP image prompts",
                ));
            }
            let request = NewSessionRequest {
                cwd: launch.cwd.display().to_string(),
                mcp_servers: mcp_servers.iter().map(to_wire_mcp).collect(),
            };
            if reloadable.is_some() && !init.agent_capabilities.load_session {
                return Err(RpcError::method_not_found(method::SESSION_LOAD));
            }
            let session: NewSessionResponse =
                if let Some(id) = reloadable.as_ref().and_then(|r| r.id) {
                    let response: ResumeSessionResponse = peer
                        .request(
                            method::SESSION_LOAD,
                            ResumeSessionRequest {
                                session_id: id.into(),
                                session: request,
                            },
                        )
                        .await?;
                    NewSessionResponse {
                        session_id: id.into(),
                        modes: response.modes,
                        config_options: response.config_options,
                    }
                } else if let Some(id) = image.as_ref().and_then(|image| image.resume.as_ref()) {
                    if init
                        .agent_capabilities
                        .session_capabilities
                        .resume
                        .is_none()
                    {
                        return Err(RpcError::method_not_found(method::SESSION_RESUME));
                    }
                    let response: ResumeSessionResponse = peer
                        .request(
                            method::SESSION_RESUME,
                            ResumeSessionRequest {
                                session_id: id.clone(),
                                session: request,
                            },
                        )
                        .await?;
                    NewSessionResponse {
                        session_id: id.clone(),
                        modes: response.modes,
                        config_options: response.config_options,
                    }
                } else {
                    peer.request(method::SESSION_NEW, request).await?
                };
            Ok::<_, RpcError>((init, session))
        };
        let (init, session) = match tokio::time::timeout(INIT_TIMEOUT, handshake).await {
            Ok(Ok(result)) => result,
            Ok(Err(err)) => {
                shutting_down.store(true, Ordering::SeqCst);
                process.start_kill();
                return Err(CoreError::Agent(
                    tail.describe(&format!("ACP handshake failed: {err}")).await,
                ));
            }
            Err(_) => {
                shutting_down.store(true, Ordering::SeqCst);
                process.start_kill();
                return Err(CoreError::Agent("ACP handshake timed out".into()));
            }
        };
        if init.protocol_version != PROTOCOL_VERSION {
            tracing::warn!(
                version = init.protocol_version,
                "agent speaks a different ACP version"
            );
        }
        // One ACP process belongs to one reloadable session. Set the expected
        // identity before accepting live updates or permission requests.
        let _ = handler.session_id.set(session.session_id.clone());
        let published_id = match &reloadable {
            Some(r) => format!("{}{}", r.prefix, session.session_id),
            None => session.session_id.clone(),
        };

        if image.is_none() && reloadable.is_none() {
            emit(
                &events,
                SessionEventKind::Started {
                    session_id: published_id.clone(),
                },
            );
        }
        let this = Self {
            peer,
            session_id: session.session_id.clone(),
            published_id,
            reloadable: reloadable.is_some(),
            turn: Mutex::new(()),
            model_options: Mutex::new(session.config_options.clone().unwrap_or_default()),
            process,
            pending_instructions: Mutex::new(instructions),
            events: events.clone(),
            shutting_down,
            session_closed: AtomicBool::new(false),
            reader_task: Mutex::new(Some(reader_task)),
            // PDFs would need `embeddedContext` and a resource block, which is not wired;
            // only images are sent as such.
            attachments: AttachmentSupport {
                image: init.agent_capabilities.prompt_capabilities.image,
                pdf: false,
                text: true,
            },
            can_close: init.agent_capabilities.session_capabilities.close.is_some(),
            agent_info: init.agent_info,
        };
        if let Some(image) = image {
            let configured = tokio::time::timeout(INIT_TIMEOUT, async {
                // The native driver configures bypass at launch and other modes below.
                let applied = this
                    .configure(&session, PermissionPolicy::Deny, model.as_deref())
                    .await;
                this.configure_image_turn(&session, &image, applied.as_deref())
                    .await
            })
            .await
            .map_err(|_| CoreError::Agent("Antigravity ACP configuration timed out".into()));
            match configured {
                Ok(Ok(())) => {}
                Ok(Err(err)) | Err(err) => {
                    this.shutdown().await;
                    return Err(err);
                }
            }
        } else if reloadable.is_some() {
            // Use the normal per-request permission callback even when the user
            // chose an unrestricted session. Never select a vendor bypass mode.
            if let Some(model) = model.as_deref() {
                let configured =
                    tokio::time::timeout(INIT_TIMEOUT, this.set_model(Some(model), None))
                        .await
                        .unwrap_or_else(|_| {
                            Err(CoreError::Agent("ACP model selection timed out".into()))
                        });
                if let Err(err) = configured {
                    this.shutdown().await;
                    return Err(err);
                }
            }
            emit(
                &this.events,
                SessionEventKind::Started {
                    session_id: this.published_id.clone(),
                },
            );
        } else {
            this.configure(&session, permission, model.as_deref()).await;
        }
        Ok(this)
    }

    async fn configure_image_turn(
        &self,
        session: &NewSessionResponse,
        image: &ImageTurnOptions,
        applied_effort: Option<&str>,
    ) -> Result<(), CoreError> {
        let configure = async {
            if let Some(mode_id) = image.mode
                && session
                    .modes
                    .as_ref()
                    .is_none_or(|modes| modes.current_mode_id != mode_id)
            {
                self.peer
                    .request::<_, Value>(
                        method::SESSION_SET_MODE,
                        SetSessionModeRequest {
                            session_id: self.session_id.clone(),
                            mode_id: mode_id.into(),
                        },
                    )
                    .await?;
            }
            if let Some(effort) = image.effort.as_deref() {
                let options = session.config_options.as_deref().unwrap_or_default();
                self.set_effort(options, effort, applied_effort).await?;
            }
            Ok::<_, RpcError>(())
        };
        configure
            .await
            .map_err(|err| CoreError::Agent(err.to_string()))
    }

    pub(crate) async fn close_image_turn(&self) {
        self.shutdown().await;
    }

    /// Selects `effort` on the session's effort option, unless it is already current or
    /// `applied` (the value an earlier step selected from the stale `options`). Returns the
    /// value the option holds afterwards; `None` when the agent offers no such option or
    /// value.
    async fn set_effort(
        &self,
        options: &[Value],
        effort: &str,
        applied: Option<&str>,
    ) -> Result<Option<String>, RpcError> {
        let Some(option) = find_select_option(options, is_effort_option) else {
            return Ok(None);
        };
        let Some(value) = option.resolve(effort) else {
            return Ok(None);
        };
        if value.value != option.current && applied != Some(value.value.as_str()) {
            self.peer
                .request::<_, Value>(
                    method::SESSION_SET_CONFIG_OPTION,
                    SetSessionConfigOptionRequest {
                        session_id: self.session_id.clone(),
                        config_id: option.id.clone(),
                        value: value.value.clone(),
                    },
                )
                .await?;
        }
        Ok(Some(value.value.clone()))
    }

    /// Applies the permission mode and model. Returns the effort value selected along the
    /// way (from a combined model slug), so a later step does not send it again.
    async fn configure(
        &self,
        session: &NewSessionResponse,
        permission: PermissionPolicy,
        model: Option<&str>,
    ) -> Option<String> {
        let warn = |message: String| emit(&self.events, SessionEventKind::Warning { message });

        if permission == PermissionPolicy::Bypass
            && let Some(modes) = &session.modes
        {
            match bypass_mode(&modes.available_modes) {
                Some(mode) if mode.id == modes.current_mode_id => {}
                Some(mode) => {
                    let request = SetSessionModeRequest {
                        session_id: self.session_id.clone(),
                        mode_id: mode.id.clone(),
                    };
                    if let Err(err) = self
                        .peer
                        .request::<_, Value>(method::SESSION_SET_MODE, request)
                        .await
                    {
                        warn(format!("cannot switch to mode {}: {err}", mode.id));
                    }
                }
                None if !modes.available_modes.is_empty() => warn(format!(
                    "no unrestricted mode among {}; staying in {:?}, so the agent may be \
                     sandboxed or ask for approvals",
                    modes
                        .available_modes
                        .iter()
                        .map(|m| m.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    modes.current_mode_id
                )),
                None => {}
            }
        }

        let wanted = model?;
        let options = session.config_options.as_deref().unwrap_or_default();
        let Some(option) =
            find_select_option(options, |id, cat| cat == Some("model") || id == "model")
        else {
            warn(format!(
                "agent offers no model option; relying on its default instead of {wanted:?}"
            ));
            return None;
        };
        let Some(value) = option.resolve(wanted) else {
            let available: Vec<_> = option.values.iter().map(|v| v.value.as_str()).collect();
            warn(format!(
                "model {wanted:?} not offered (available: {})",
                available.join(", ")
            ));
            return None;
        };
        if value.value != option.current {
            let request = SetSessionConfigOptionRequest {
                session_id: self.session_id.clone(),
                config_id: option.id.clone(),
                value: value.value.clone(),
            };
            if let Err(err) = self
                .peer
                .request::<_, Value>(method::SESSION_SET_CONFIG_OPTION, request)
                .await
            {
                warn(format!("cannot select model {}: {err}", value.value));
            }
        }
        // When a combined slug (`gemini-4-neon-medium`) resolved to a base ACP model
        // (`gemini-4-neon`), also forward the stripped effort suffix if ACP exposes an effort
        // / thought_level config option.
        if let Some((_, effort)) = split_effort_suffix(wanted)
            && !value.value.eq_ignore_ascii_case(wanted)
        {
            return match self.set_effort(options, effort, None).await {
                Ok(applied) => applied,
                Err(err) => {
                    warn(format!("cannot select effort {effort}: {err}"));
                    None
                }
            };
        }
        None
    }

    /// The prompt blocks for one turn: instructions once, the message, then each file as
    /// what the agent takes.
    async fn prompt_blocks(
        &self,
        prompt: &Prompt,
        require_images: bool,
    ) -> Result<Vec<ContentBlock>, CoreError> {
        let mut blocks = Vec::new();
        if let Some(instructions) = self.pending_instructions.lock().await.take() {
            blocks.push(ContentBlock::Text { text: instructions });
        }
        blocks.push(ContentBlock::Text {
            text: prompt.text.clone(),
        });
        for attachment in &prompt.attachments {
            blocks.push(match attachment.kind() {
                Some(AttachmentKind::Image) if self.attachments.image => {
                    match tokio::fs::read(&attachment.path).await {
                        Ok(bytes) => ContentBlock::Image {
                            data: STANDARD.encode(bytes),
                            mime_type: attachment.mime.clone(),
                        },
                        Err(err) if require_images => {
                            return Err(CoreError::Agent(format!(
                                "cannot read image attachment {}: {err}",
                                attachment.name
                            )));
                        }
                        // Unreadable now: named, so the agent still hears about it.
                        Err(_) => ContentBlock::Text {
                            text: attachment.reference(),
                        },
                    }
                }
                Some(AttachmentKind::Text) => match attachment.inline_text() {
                    Some(text) => ContentBlock::Text {
                        text: attachment.as_file_block(&text),
                    },
                    None => ContentBlock::Text {
                        text: attachment.reference(),
                    },
                },
                // A kind this agent did not say it takes (or one this client does not
                // send as such): named, never dropped.
                _ => ContentBlock::Text {
                    text: attachment.reference(),
                },
            });
        }
        Ok(blocks)
    }

    pub(crate) async fn prompt_with_images(
        &self,
        prompt: &Prompt,
    ) -> Result<TurnOutcome, CoreError> {
        self.run_prompt(self.prompt_blocks(prompt, true).await?)
            .await
    }

    /// Sends one turn's blocks and waits for it to end.
    async fn run_prompt(&self, prompt: Vec<ContentBlock>) -> Result<TurnOutcome, CoreError> {
        let _turn = self.turn.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(CoreError::Agent("the session has ended".into()));
        }
        emit(
            &self.events,
            SessionEventKind::TurnStarted { turn_id: None },
        );
        let response: PromptResponse = self
            .peer
            .request(
                method::SESSION_PROMPT,
                PromptRequest {
                    session_id: self.session_id.clone(),
                    prompt,
                },
            )
            .await
            .map_err(|e| CoreError::Agent(e.to_string()))?;
        let stop_reason = stop_reason(&response.stop_reason);
        emit(
            &self.events,
            SessionEventKind::TurnCompleted {
                turn_id: None,
                stop_reason,
            },
        );
        Ok(TurnOutcome {
            stop_reason,
            turn_id: None,
        })
    }
}

#[async_trait]
impl DriverSession for AcpSession {
    fn session_id(&self) -> &str {
        &self.published_id
    }

    async fn prompt(&self, text: &str) -> Result<TurnOutcome, CoreError> {
        self.run_prompt(self.prompt_blocks(&Prompt::text(text), false).await?)
            .await
    }

    /// Images go as ACP image blocks when the agent declared them; text is inlined or
    /// named by path.
    async fn prompt_with(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        self.run_prompt(self.prompt_blocks(prompt, false).await?)
            .await
    }

    fn attachment_support(&self) -> Option<AttachmentSupport> {
        Some(self.attachments)
    }

    async fn interrupt(&self) -> Result<(), CoreError> {
        self.peer
            .notify(
                method::SESSION_CANCEL,
                CancelNotification {
                    session_id: self.session_id.clone(),
                },
            )
            .map_err(|e| CoreError::Agent(e.to_string()))
    }

    async fn suspend(&self) -> Result<(), CoreError> {
        if !self.reloadable {
            return Err(CoreError::Agent(
                "this ACP session cannot be suspended".into(),
            ));
        }
        let _turn = self
            .turn
            .try_lock()
            .map_err(|_| CoreError::Agent("a turn is running".into()))?;
        self.shutdown().await;
        Ok(())
    }

    async fn set_model(&self, model: Option<&str>, effort: Option<&str>) -> Result<(), CoreError> {
        if !self.reloadable {
            return Err(CoreError::Agent(
                "this ACP session cannot switch models".into(),
            ));
        }
        let _turn = self
            .turn
            .try_lock()
            .map_err(|_| CoreError::Agent("a turn is running".into()))?;
        let mut options = self.model_options.lock().await;
        let Some(model) = model else {
            return Ok(());
        };
        let option = find_select_option(&options, |id, category| {
            category == Some("model") || id == "model"
        })
        .ok_or_else(|| CoreError::Agent("this ACP agent offers no model selector".into()))?;
        let value = option
            .resolve(model)
            .ok_or_else(|| CoreError::Agent(format!("ACP model {model:?} is not offered")))?;
        if value.value != option.current {
            let response: ResumeSessionResponse = self
                .peer
                .request(
                    method::SESSION_SET_CONFIG_OPTION,
                    SetSessionConfigOptionRequest {
                        session_id: self.session_id.clone(),
                        config_id: option.id.clone(),
                        value: value.value.clone(),
                    },
                )
                .await
                .map_err(|err| CoreError::Agent(err.to_string()))?;
            let updated = response.config_options.ok_or_else(|| {
                CoreError::Agent("ACP model selection did not return updated config options".into())
            })?;
            let current = find_select_option(&updated, |id, _| id == option.id)
                .ok_or_else(|| CoreError::Agent("ACP model selector disappeared".into()))?;
            if current.current != value.value {
                return Err(CoreError::Agent(format!(
                    "ACP selected model {:?} instead of {:?}",
                    current.current, value.value
                )));
            }
            *options = updated;
        }
        if let Some(effort) = effort {
            self.set_effort(&options, effort, None)
                .await
                .map_err(|err| CoreError::Agent(err.to_string()))?;
        }
        Ok(())
    }

    async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if self.can_close && !self.session_closed.swap(true, Ordering::SeqCst) {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.peer.request::<_, Value>(
                    method::SESSION_CLOSE,
                    serde_json::json!({ "sessionId": self.session_id }),
                ),
            )
            .await;
        }
        self.process.start_kill();
        let _ = self.process.exit_within(Duration::from_secs(5)).await;
        if let Some(mut task) = self.reader_task.lock().await.take()
            && tokio::time::timeout(Duration::from_secs(2), &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
}

/// The mode that lets the agent act without approvals or sandbox, by the names agents use:
/// Claude Code `bypassPermissions`, Codex `agent-full-access`, others `yolo`.
pub(super) fn bypass_mode(modes: &[SessionMode]) -> Option<&SessionMode> {
    const KEYWORDS: [&str; 4] = ["bypass", "full-access", "full_access", "yolo"];
    KEYWORDS
        .iter()
        .find_map(|keyword| modes.iter().find(|m| m.id.to_lowercase().contains(keyword)))
}

fn stop_reason(raw: &str) -> StopReason {
    match raw {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "max_turn_requests" => StopReason::MaxTurnRequests,
        "refusal" => StopReason::Refusal,
        "cancelled" => StopReason::Cancelled,
        _ => StopReason::EndTurn,
    }
}

fn to_wire_mcp(spec: &McpServerSpec) -> McpServerStdio {
    McpServerStdio {
        name: spec.name.clone(),
        command: spec.command.display().to_string(),
        args: spec.args.clone(),
        env: spec
            .env
            .iter()
            .map(|(name, value)| EnvVariable {
                name: name.clone(),
                value: value.clone(),
            })
            .collect(),
    }
}
