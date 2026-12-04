use crossagents_core::{
    Agent, AgentId, CoreError, EventKind, MessageId, NEW_SESSION, PermissionPolicy, RESUME_SESSION,
};

use super::{Control, Runtime, publish};

impl Runtime {
    /// The persisted conversation to resume on the next open, for a resumable driver.
    /// Explicit segment pins take precedence over the last emitted session ID.
    pub(crate) async fn previous_session(&self, agent: &Agent) -> Result<Option<String>, CoreError> {
        if agent.context_lost().is_some() || agent.config.get(NEW_SESSION).is_some() {
            return Ok(None);
        }
        if let Some(id) = agent.config.get(RESUME_SESSION).and_then(|v| v.as_str()) {
            return Ok(Some(id.to_owned()));
        }
        self.store().last_session_id(agent.id).await
    }

    /// Takes back a message that is still waiting for its turn.
    pub(crate) async fn withdraw(&self, id: AgentId, message_id: MessageId) -> Result<(), CoreError> {
        let agent = self.store().get_agent(id).await?;
        let inbox = {
            let live_map = self.inner.live.lock().await;
            if let Some(live) = live_map.get(&agent.id) {
                Some(live.inbox.clone())
            } else {
                self.inner.carried.lock().await.get(&agent.id).cloned()
            }
        };
        let Some(inbox) = inbox else {
            return Err(CoreError::Conflict(
                "the message is not waiting: it already started, or is unknown".into(),
            ));
        };
        let _notice_gate = self.inner.notice_state.gate.lock().await;
        let _admission = inbox.admit.lock().await;
        if !inbox.withdraw(message_id) {
            return Err(CoreError::Conflict(
                "the message is not waiting: it already started, or is unknown".into(),
            ));
        }
        if let Err(err) = self.store().settle_carried_notices(message_id, false).await {
            tracing::warn!(%message_id, error = %err, "cannot release notices a withdrawn message carried");
        }
        self.inner
            .notice_state
            .clear_digest_if(agent.id, message_id);
        publish(
            &self.inner.bus,
            EventKind::AgentInputWithdrawn {
                id: agent.id,
                message_id,
            },
        )
        .await;
        self.announce_delivery(agent.id).await;
        Ok(())
    }

    pub(crate) async fn cancel(&self, id: AgentId) -> Result<(), CoreError> {
        let agent = self.store().get_agent(id).await?;
        let live = self.inner.live.lock().await.get(&agent.id).cloned();
        match live {
            Some(live) => {
                if let Some(handler) = &live.permissions {
                    handler
                        .cancel_approvals(
                            crossagents_core::tool_lifecycle::ApprovalCancellationReason::Human,
                        )
                        .await;
                }
                live.session.interrupt().await
            }
            None => Err(CoreError::Conflict(format!(
                "agent {} is not running",
                agent.name
            ))),
        }
    }

    /// The slash commands and skills the agent's own CLI reports for its live session
    /// (Claude Code's `system/init`). `known` is false when nothing has started, or the
    /// driver does not report them, and `note` says which.
    pub(crate) async fn commands(
        &self,
        id: AgentId,
    ) -> Result<crossagents_api_types::AgentCommandsResponse, CoreError> {
        let agent = self.store().get_agent(id).await?;
        let live = self.inner.live.lock().await.get(&agent.id).cloned();
        let (commands, note) = match live {
            Some(live) => match live.session.commands() {
                Some(commands) => (commands, None),
                None => (Vec::new(), Some("这个驱动不报告自带指令".to_owned())),
            },
            None => (Vec::new(), Some("还没启动过会话".to_owned())),
        };
        Ok(crossagents_api_types::AgentCommandsResponse {
            known: note.is_none(),
            commands,
            note,
        })
    }

    /// Summarises the running session's history to free context.
    pub(crate) async fn compact(&self, id: AgentId) -> Result<(), CoreError> {
        let agent = self.store().get_agent(id).await?;
        let live = self.inner.live.lock().await.get(&agent.id).cloned();
        let Some(live) = live else {
            return Err(CoreError::Conflict(format!(
                "agent {} is not running",
                agent.name
            )));
        };
        // A long history takes minutes to summarise; a caller that stops waiting (the GUI's
        // request timeout) must not cancel it halfway and leave the session mid-compaction.
        let session = live.session.clone();
        let control = live.control.clone();
        tokio::spawn(async move {
            let result = session.compact().await;
            if result.is_ok() {
                // The stream rules sent before are no longer in the context.
                let _ = control.send(Control::Compacted);
            }
            result
        })
        .await
        .map_err(|err| CoreError::Agent(format!("compaction stopped: {err}")))?
    }

    /// Changes the agent's model and, when `effort` is given, its reasoning effort (empty:
    /// the model's default; kept in `config.effort`, which drivers read at launch), and, when
    /// `speed` is given, its speed tier (empty: the standard speed; kept in `config.speed`).
    /// A running session switches from its next turn when the driver can; otherwise all apply
    /// when the session next starts.
    pub(crate) async fn set_model(
        &self,
        id: AgentId,
        model: Option<String>,
        effort: Option<String>,
        speed: Option<String>,
    ) -> Result<Agent, CoreError> {
        let mut agent = self.store().get_agent(id).await?;
        let (from_model, from_effort) = (agent.model.clone(), effort_of(&agent));
        self.store()
            .update_agent_model(agent.id, model.as_deref())
            .await?;
        agent.model = model;
        let mut effort = effort;
        if let Some(model_id) = agent.model.as_deref()
            && let Ok(resolved) = self.resolve_driver(&agent).await
            && let Some(allowed) = resolved.driver.model_efforts(model_id)
        {
            let target = effort.as_deref().or(from_effort.as_deref()).unwrap_or("");
            if !target.is_empty() && !allowed.iter().any(|a| a.eq_ignore_ascii_case(target)) {
                effort = Some(String::new());
            }
        }
        if effort.is_some() || speed.is_some() {
            if !agent.config.is_object() {
                agent.config = serde_json::json!({});
            }
            if let Some(config) = agent.config.as_object_mut() {
                for (key, value) in [("effort", &effort), ("speed", &speed)] {
                    match value {
                        Some(v) if v.is_empty() => {
                            config.remove(key);
                        }
                        Some(v) => {
                            config.insert(key.into(), v.clone().into());
                        }
                        None => {}
                    }
                }
            }
            self.store()
                .update_agent_config(agent.id, &agent.config)
                .await?;
        }
        let live = self.inner.live.lock().await.get(&agent.id).cloned();
        if let Some(live) = live {
            if agent.model.is_some() || effort.is_some() {
                match live
                    .session
                    .set_model(agent.model.as_deref(), effort.as_deref())
                    .await
                {
                    Ok(()) | Err(CoreError::Unsupported(_)) => {}
                    Err(err) => return Err(err),
                }
            }
            if let Some(speed) = &speed {
                match live
                    .session
                    .set_speed(Some(speed.as_str()).filter(|s| !s.is_empty()))
                    .await
                {
                    Ok(()) | Err(CoreError::Unsupported(_)) => {}
                    Err(err) => return Err(err),
                }
            }
        }
        agent.updated_at = chrono::Utc::now();
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        let to_effort = effort_of(&agent);
        if (&agent.model, &to_effort) != (&from_model, &from_effort) {
            let note = switch_note(&from_model, &from_effort, &agent.model, &to_effort);
            self.tell_later(agent.id, "model", note).await;
            publish(
                &self.inner.bus,
                EventKind::AgentModelChanged {
                    id: agent.id,
                    model: agent.model.clone(),
                    effort: to_effort,
                    from_model,
                    from_effort,
                },
            )
            .await;
        }
        Ok(agent)
    }
}

/// The reasoning effort the agent's config asks for; `None` is the model's default.
pub(super) fn effort_of(agent: &Agent) -> Option<String> {
    agent
        .config
        .get("effort")
        .and_then(|v| v.as_str())
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
}

/// What the agent is told about a switch, so it does not guess from replies by another model
/// earlier in the conversation.
fn switch_note(
    from_model: &Option<String>,
    from_effort: &Option<String>,
    model: &Option<String>,
    effort: &Option<String>,
) -> String {
    let name = |v: &Option<String>| v.clone().unwrap_or_else(|| "default".into());
    format!(
        "[CrossAgents] From this message on you run on model {} (was {}) with reasoning effort {} (was {}). Earlier replies in this conversation may come from the previous setting.",
        name(model),
        name(from_model),
        name(effort),
        name(from_effort),
    )
}

pub(super) fn permission_of(agent: &Agent) -> PermissionPolicy {
    agent
        .config
        .get("permission")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

pub(super) fn command_of(agent: &Agent) -> Option<Vec<String>> {
    agent
        .config
        .get("command")
        .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
        .filter(|c| !c.is_empty())
}
