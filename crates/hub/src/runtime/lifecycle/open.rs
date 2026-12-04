use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossagents_core::{
    Agent, AgentStatus, CoreError, DriverSession, EventKind, RESUME_SESSION, SessionEvent,
    SessionSpec,
};
use tokio::sync::mpsc;

use super::SessionExtras;
use crate::runtime::controls::{command_of, permission_of};
use crate::runtime::tool_evidence::{SessionOrigin, ToolEvidence};
use crate::runtime::{Channels, McpSessionBinding, NEW_SESSION, Runtime, publish, set_status};

const OPEN_TIMEOUT: Duration = Duration::from_secs(90);

impl Runtime {
    /// Opens (or resumes) the agent's session; the caller holds its lock. With `carry` a
    /// session that cannot be resumed is an error instead of a new one: the agent was moved
    /// to work with its conversation.
    pub(in crate::runtime) async fn open(&self, agent: &Agent, carry: bool) -> Result<(), CoreError> {
        let agent = agent.clone();
        let resolved = match self.resolve_driver(&agent).await {
            Ok(resolved) => resolved,
            Err(err) => {
                let err = match err {
                    CoreError::NotFound { .. } => {
                        CoreError::Agent(format!("unknown plugin {:?}", agent.plugin))
                    }
                    other => other,
                };
                publish(
                    &self.inner.bus,
                    EventKind::AgentError {
                        id: agent.id,
                        message: err.to_string(),
                    },
                )
                .await;
                set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                self.announce_delivery(agent.id).await;
                return Err(err);
            }
        };

        set_status(&self.inner.bus, agent.id, AgentStatus::Starting).await;
        if let Some(message) = resolved.warning {
            publish(
                &self.inner.bus,
                EventKind::AgentWarning {
                    id: agent.id,
                    message,
                },
            )
            .await;
        }
        let extras = match &self.inner.setup {
            Some(setup) => match setup.prepare(&agent).await {
                Ok(extras) => extras,
                Err(err) => {
                    publish(
                        &self.inner.bus,
                        EventKind::AgentError {
                            id: agent.id,
                            message: err.to_string(),
                        },
                    )
                    .await;
                    set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                    self.announce_delivery(agent.id).await;
                    return Err(err);
                }
            },
            None => SessionExtras::default(),
        };
        let (account, context_windows) = match &self.inner.setup {
            Some(setup) => setup.context_windows(&agent).await,
            None => (None, HashMap::new()),
        };
        let (mut events_tx, mut events_rx) = mpsc::unbounded_channel();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let generation = self.inner.generation.fetch_add(1, Ordering::Relaxed);

        let effective = extras.permission.unwrap_or_else(|| permission_of(&agent));
        let worker_permission = self.worker_permission(&agent, effective).await?;
        // A crash during launch must not leave a receipt for an older process.
        if let Err(err) = self
            .store()
            .set_worker_session_permission(agent.id, None)
            .await
        {
            self.revoke_credential(extras.credential.as_deref()).await;
            return Err(err);
        }
        // The physical session identity is established before any permission callback.
        let mut tool_evidence = match ToolEvidence::open(
            &self.inner.bus,
            agent.id,
            SessionOrigin::Opened,
        )
        .await
        {
            Ok(evidence) => evidence,
            Err(error) => {
                self.revoke_credential(extras.credential.as_deref()).await;
                return Err(error);
            }
        };
        let mut permissions = extras.permissions.clone();
        if let Some(setup) = &self.inner.setup && let Some(token) = &extras.credential {
            setup.bind_mcp_session(token, McpSessionBinding::Opened(tool_evidence.instance())).await;
        }
        if let Some(handler) = &permissions {
            handler.bind_approval_session(tool_evidence.instance());
        }
        let spec =
            |events: &mpsc::UnboundedSender<SessionEvent>,
             permissions: Option<Arc<dyn crossagents_core::PermissionHandler>>| {
                SessionSpec {
                    agent: agent.clone(),
                    mcp_servers: extras.mcp_servers.clone(),
                    permission: effective,
                    permissions,
                    command: command_of(&agent),
                    instructions: extras.instructions.clone(),
                    env: extras.env.clone(),
                    events: events.clone(),
                    context_windows: context_windows.clone(),
                }
            };
        // Carry on the agent's last conversation when the driver can, unless it is known
        // not to carry on from where the agent is now.
        let lost = agent.context_lost().map(str::to_owned);
        // A renewed session (a new round's lead) starts fresh without a warning: it is the
        // normal way a round starts, and the handoff in its kickoff carries the facts.
        let renewed = agent.config.get(NEW_SESSION).is_some();
        // A segment's session rejoined by id (`begin_segment`), or the teammate's own
        // conversation put back when a segment ended: that one, not the last it started.
        let pinned = agent
            .config
            .get(RESUME_SESSION)
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let previous = if resolved.driver.capabilities().resume {
            self.previous_session(&agent).await.unwrap_or_default()
        } else {
            None
        };
        let opened = match previous {
            Some(previous) => match tokio::time::timeout(
                OPEN_TIMEOUT,
                resolved
                    .driver
                    .resume(&previous, spec(&events_tx, permissions.clone())),
            )
            .await
            .unwrap_or_else(|_| Err(CoreError::Agent("启动会话超时（超过 90 秒）".into())))
            {
                Ok(session) => Ok(session),
                Err(err) if carry => Err(CoreError::Agent(format!(
                    "cannot resume {}'s session in {} ({err}): its context was not carried over",
                    agent.name,
                    agent.cwd.display()
                ))),
                Err(err) => {
                    publish(
                        &self.inner.bus,
                        EventKind::AgentWarning {
                            id: agent.id,
                            message: format!(
                                "cannot resume the previous session ({err}); started a new one"
                            ),
                        },
                    )
                    .await;
                    // A channel of its own: what the failed attempt still reports (its
                    // process exiting) must not end the new session.
                    (events_tx, events_rx) = mpsc::unbounded_channel();
                    // A failed resume and its pending permissions belong to
                    // that physical attempt. A fresh process receives a new
                    // authority and cannot be authorized by an old card.
                    if let Some(handler) = &permissions {
                        handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded).await;
                    }
                    async {
                        if permissions.is_some() {
                            let setup = self.inner.setup.as_ref().ok_or_else(|| {
                                CoreError::Conflict(
                                    "cannot restore the session's permission handler".into(),
                                )
                            })?;
                            let (policy, handler) = setup.permissions(&agent).await;
                            if handler.is_none()
                                || policy.unwrap_or_else(|| permission_of(&agent)) != effective
                            {
                                return Err(CoreError::Conflict(
                                    "permission changed during session launch".into(),
                                ));
                            }
                            permissions = handler;
                        }
                        tool_evidence = ToolEvidence::open(
                            &self.inner.bus,
                            agent.id,
                            SessionOrigin::Opened,
                        )
                        .await?;
                        if let Some(setup) = &self.inner.setup && let Some(token) = &extras.credential {
                            setup.bind_mcp_session(token, McpSessionBinding::ReusedAfterFailedLaunch).await;
                        }
                        if let Some(handler) = &permissions {
                            handler.bind_approval_session(tool_evidence.instance());
                        }
                        tokio::time::timeout(
                            OPEN_TIMEOUT,
                            resolved.driver.open(spec(&events_tx, permissions.clone())),
                        )
                        .await
                        .unwrap_or_else(|_| {
                            Err(CoreError::Agent("启动会话超时（超过 90 秒）".into()))
                        })
                    }
                    .await
                }
            },
            None => tokio::time::timeout(
                OPEN_TIMEOUT,
                resolved.driver.open(spec(&events_tx, permissions.clone())),
            )
            .await
            .unwrap_or_else(|_| Err(CoreError::Agent("启动会话超时（超过 90 秒）".into()))),
        };
        drop(events_tx);
        let session: Arc<dyn DriverSession> = match opened {
            Ok(session) => Arc::from(session),
            Err(err) => {
                if let Some(handler) = &permissions {
                    handler.cancel_approvals(crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded).await;
                }
                self.revoke_credential(extras.credential.as_deref()).await;
                publish(
                    &self.inner.bus,
                    EventKind::AgentError {
                        id: agent.id,
                        message: err.to_string(),
                    },
                )
                .await;
                set_status(&self.inner.bus, agent.id, AgentStatus::Error).await;
                self.announce_delivery(agent.id).await;
                return Err(err);
            }
        };

        // Only now that the new session is up: a start that failed says it again next time.
        // Both marks are cleared once the new session is up. A renewed session (a round the lead
        // chose to start) is not a loss of context: its handoff is in the kickoff, so no warning.
        if renewed {
            self.forget_mark(agent.id, NEW_SESSION).await;
        }
        if pinned.is_some() {
            self.forget_mark(agent.id, RESUME_SESSION).await;
        }
        if let Some(why) = lost {
            self.forget_lost_context(agent.id).await;
            if !renewed {
                publish(
                    &self.inner.bus,
                    EventKind::AgentWarning {
                        id: agent.id,
                        message: format!("这是新会话，没有带上之前的上下文：{why}"),
                    },
                )
                .await;
            }
        }

        if let Err(err) = self
            .record_worker_permission(agent.id, worker_permission)
            .await
        {
            self.revoke_credential(extras.credential.as_deref()).await;
            if let Some(handler) = &permissions {
                handler
                    .cancel_approvals(
                        crossagents_core::tool_lifecycle::ApprovalCancellationReason::SessionEnded,
                    )
                    .await;
            }
            session.shutdown().await;
            return Err(err);
        }
        // Drivers that do not report what a turn changed get it worked out by the hub.
        let diff_dir = (!resolved.driver.capabilities().structured_diff).then(|| agent.cwd.clone());
        self.install(
            agent.id,
            session,
            Channels {
                account,
                events: events_rx,
                control_tx,
                control_rx,
                generation,
                credential: extras.credential,
                worker_permission,
                permissions,
                tool_evidence,
            },
            diff_dir,
            SessionOrigin::Opened,
            resolved.driver.capabilities().steer,
        )
        .await?;
        Ok(())
    }
}
