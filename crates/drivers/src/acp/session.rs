mod configuration;
mod handshake;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_core::{
    AttachmentKind, AttachmentSupport, CoreError, DriverSession, PermissionHandler,
    PermissionPolicy, Prompt, SessionEvent, SessionEventKind, StopReason, TurnOutcome,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use super::events::ClientHandler;
use super::wire::{
    ContentBlock, Implementation, PROTOCOL_VERSION, PromptRequest, PromptResponse,
    ProtocolSessionId, SessionIdParams, SessionMode, method,
};
use super::{AcpOptions, ImageTurnOptions};
use crate::jsonrpc::RpcPeer;
use crate::process::resolve_program;

const INIT_TIMEOUT: Duration = Duration::from_secs(180);

pub struct AcpSession {
    peer: RpcPeer,
    handler: Arc<ClientHandler>,
    protocol_session_id: ProtocolSessionId,
    /// The identity reported to the hub and persisted for driver-level resume.
    session_identity: String,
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
struct Reloadable {
    protocol_session_id: Option<ProtocolSessionId>,
    identity_prefix: &'static str,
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
        protocol_session_id: Option<&str>,
        identity_prefix: &'static str,
    ) -> Result<Self, CoreError> {
        let reloadable = Reloadable {
            protocol_session_id: protocol_session_id.map(ProtocolSessionId::new),
            identity_prefix,
        };
        Self::start_inner(opts, permissions, None, Some(reloadable)).await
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
        reloadable: Option<Reloadable>,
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
            protocol_session_id: Default::default(),
            active_prompt: Default::default(),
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

        let handshake = handshake::open(
            &peer,
            &launch,
            &mcp_servers,
            image.as_ref(),
            reloadable.as_ref(),
        );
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
        // protocol ID before accepting live updates or permission requests.
        let protocol_session_id = session.session_id.clone();
        let _ = handler.protocol_session_id.set(protocol_session_id.clone());
        let session_identity = match &reloadable {
            Some(r) => format!("{}{}", r.identity_prefix, protocol_session_id.as_str()),
            None => protocol_session_id.as_str().to_owned(),
        };

        if image.is_none() && reloadable.is_none() {
            emit(
                &events,
                SessionEventKind::Started {
                    session_id: session_identity.clone(),
                },
            );
        }
        let this = Self {
            peer,
            handler,
            protocol_session_id,
            session_identity,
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
                Ok(Ok(())) => {
                    emit(
                        &this.events,
                        SessionEventKind::ToolScopeStarted {
                            session_id: this.protocol_session_id.as_str().to_owned(),
                            turn_scoped: true,
                        },
                    );
                }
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
                    tokio::time::timeout(INIT_TIMEOUT, this.select_model(Some(model), None))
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
                SessionEventKind::ToolScopeStarted {
                    session_id: this.protocol_session_id.as_str().to_owned(),
                    turn_scoped: false,
                },
            );
            emit(
                &this.events,
                SessionEventKind::Started {
                    session_id: this.session_identity.clone(),
                },
            );
        } else {
            this.configure(&session, permission, model.as_deref()).await;
        }
        Ok(this)
    }

    pub(crate) async fn close_image_turn(&self) {
        self.shutdown().await;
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
        if crate::lock_unpoisoned(&self.handler.active_prompt).is_some() {
            return Err(CoreError::Conflict(
                "the previous ACP prompt has not settled".into(),
            ));
        }
        emit(
            &self.events,
            SessionEventKind::TurnStarted { turn_id: None },
        );
        let handler = self.handler.clone();
        let response: PromptResponse = self
            .peer
            .request_with_boundary(
                method::SESSION_PROMPT,
                PromptRequest {
                    session_id: self.protocol_session_id.clone(),
                    prompt,
                },
                move |id| {
                    *crate::lock_unpoisoned(&handler.active_prompt) = Some(id);
                    Some(Box::new(move || {
                        let mut active = crate::lock_unpoisoned(&handler.active_prompt);
                        if *active == Some(id) {
                            *active = None;
                        }
                    }))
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
        &self.session_identity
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
                SessionIdParams {
                    session_id: self.protocol_session_id.clone(),
                },
            )
            .map_err(|e| CoreError::Agent(e.to_string()))
    }

    async fn suspend(&self) -> Result<(), CoreError> {
        if !self.reloadable {
            return Err(CoreError::Unsupported(
                "suspend is not supported by this ACP driver".into(),
            ));
        }
        let _turn = self
            .turn
            .try_lock()
            .map_err(|_| CoreError::Busy("a turn is running".into()))?;
        self.shutdown().await;
        Ok(())
    }

    async fn set_model(&self, model: Option<&str>, effort: Option<&str>) -> Result<(), CoreError> {
        self.select_model(model, effort).await
    }

    async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if self.can_close && !self.session_closed.swap(true, Ordering::SeqCst) {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.peer.request::<_, Value>(
                    method::SESSION_CLOSE,
                    SessionIdParams {
                        session_id: self.protocol_session_id.clone(),
                    },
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
