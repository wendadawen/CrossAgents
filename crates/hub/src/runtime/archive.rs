use std::sync::Arc;

use crossagents_core::{
    Agent, AgentId, AgentKey, CoreError, EventKind, NameSource, validate_agent_name,
};

use super::{Runtime, is_remote_agent, publish};

impl Runtime {
    /// Sends the agent back to its workspace: now when it is idle, else once its turn ends
    /// and nothing waits for it. `true` when it moved now.
    pub async fn send_home(&self, key: &AgentKey) -> Result<bool, CoreError> {
        let agent = self.store().get_agent(key).await?;
        match self.place(key, agent.home(), false).await {
            Ok(_) => Ok(true),
            Err(CoreError::Busy(_)) => {
                self.inner.going_home.lock().await.insert(agent.id);
                // Its turn may have ended in between, with nobody left to notice.
                self.settle_home(agent.id).await;
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    /// Moves an agent waiting to go home there, if it is idle now.
    async fn settle_home(&self, id: AgentId) {
        if !self.inner.going_home.lock().await.contains(&id) {
            return;
        }
        let agent = match self.store().get_agent(&AgentKey::Id(id)).await {
            Ok(agent) => agent,
            Err(_) => {
                self.inner.going_home.lock().await.remove(&id);
                return;
            }
        };
        match self.place(&AgentKey::Id(id), agent.home(), false).await {
            Ok(_) | Err(CoreError::Busy(_)) => {}
            Err(err) => {
                self.inner.going_home.lock().await.remove(&id);
                tracing::warn!(%id, error = %err, "cannot send the agent home");
            }
        }
    }

    /// Archives the agent once its turn ends and nothing waits for it: now when it is idle.
    /// `true` when it was archived now.
    pub async fn archive_after_turn(&self, key: &AgentKey) -> Result<bool, CoreError> {
        let agent = self.store().get_agent(key).await?;
        if !self.is_busy(agent.id).await {
            self.archive(&AgentKey::Id(agent.id), true).await?;
            return Ok(true);
        }
        self.inner.archiving.lock().await.insert(agent.id);
        // Its turn may have ended in between, with nobody left to notice.
        self.settle_archive(agent.id).await;
        Ok(false)
    }

    /// Archives an agent waiting to be, if it is idle now.
    async fn settle_archive(&self, id: AgentId) {
        if !self.inner.archiving.lock().await.contains(&id) || self.is_busy(id).await {
            return;
        }
        // Taken out first, so that two turns ending together archive it once.
        if !self.inner.archiving.lock().await.remove(&id) {
            return;
        }
        if let Err(err) = self.archive(&AgentKey::Id(id), true).await {
            tracing::warn!(%id, error = %err, "cannot archive the agent after its turn");
        }
    }

    /// Follows turns ending, to send home (or archive) the agents that were busy when asked.
    pub fn watch_moves(self: &Arc<Self>) {
        let this = self.clone();
        let mut events = self.inner.bus.subscribe();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        let id = match event.kind {
                            EventKind::AgentTurnCompleted { id, .. }
                            | EventKind::AgentStatusChanged { id, .. } => id,
                            _ => continue,
                        };
                        if this.inner.going_home.lock().await.contains(&id) {
                            let this = this.clone();
                            tokio::spawn(async move { this.settle_home(id).await });
                        }
                        if this.inner.archiving.lock().await.contains(&id) {
                            let this = this.clone();
                            tokio::spawn(async move { this.settle_archive(id).await });
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let ids: Vec<AgentId> =
                            this.inner.going_home.lock().await.iter().copied().collect();
                        for id in ids {
                            this.settle_home(id).await;
                        }
                        let ids: Vec<AgentId> =
                            this.inner.archiving.lock().await.iter().copied().collect();
                        for id in ids {
                            this.settle_archive(id).await;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    /// Renames the agent (people chose the name). It hears its new name with its next message;
    /// its instructions carry it from its next session.
    pub async fn rename(&self, key: &AgentKey, name: &str) -> Result<Agent, CoreError> {
        let name = name.trim();
        validate_agent_name(name)?;
        let mut agent = self.store().get_agent(key).await?;
        if agent.name == name && agent.name_source == NameSource::Chosen {
            return Ok(agent);
        }
        self.store()
            .rename_agent(agent.id, name, NameSource::Chosen)
            .await?;
        let from = std::mem::replace(&mut agent.name, name.to_owned());
        agent.name_source = NameSource::Chosen;
        agent.updated_at = chrono::Utc::now();
        if from != agent.name {
            let note = format!(
                "[CrossAgents] You have been renamed: you are {} now (was {from}). People and teammates call you {}.",
                agent.name, agent.name
            );
            self.tell_later(agent.id, "name", note).await;
        }
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        Ok(agent)
    }

    /// Sets or clears a conversation's title.
    pub async fn set_topic(
        &self,
        key: &AgentKey,
        topic: Option<String>,
    ) -> Result<Agent, CoreError> {
        let topic = topic
            .map(|t| t.trim().chars().take(120).collect::<String>())
            .filter(|t| !t.is_empty());
        let mut agent = self.store().get_agent(key).await?;
        self.store()
            .update_agent_topic(agent.id, topic.as_deref())
            .await?;
        agent.topic = topic;
        agent.updated_at = chrono::Utc::now();
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        Ok(agent)
    }

    /// Archives a conversation (stopping it) or restores it, together with the teammates it
    /// recruited: archived, they are out of the lists and stopped; every transcript stays.
    pub async fn archive(&self, key: &AgentKey, archived: bool) -> Result<Agent, CoreError> {
        let root = self.store().get_agent(key).await?;
        // Archived or restored now: nothing is left to do once its turn ends.
        self.inner.archiving.lock().await.remove(&root.id);
        let mut ids = vec![root.id];
        // Its team goes with it: the teammates it recruited for the work group it leads,
        // unless another live conversation's group also has them. People picked in from
        // existing conversations stay as they are.
        let works = self.store().list_works().await?;
        for work in works.iter().filter(|w| w.lead == root.id) {
            for member in &work.team {
                if ids.contains(member) {
                    continue;
                }
                let Ok(agent) = self.store().get_agent(&AgentKey::Id(*member)).await else {
                    continue;
                };
                let recruited = agent
                    .config
                    .get("recruited_for")
                    .and_then(|v| v.as_str())
                    .is_some_and(|w| w == work.id.to_string());
                if !recruited {
                    continue;
                }
                let mut shared = false;
                for other in works
                    .iter()
                    .filter(|o| o.id != work.id && o.team.contains(member))
                {
                    if let Ok(lead) = self.store().get_agent(&AgentKey::Id(other.lead)).await
                        && lead.archived_at.is_none()
                    {
                        shared = true;
                        break;
                    }
                }
                if !shared {
                    ids.push(*member);
                }
            }
        }
        let at = archived.then(chrono::Utc::now);
        let mut result = root;
        for id in ids {
            if archived {
                self.stop(&AgentKey::Id(id)).await?;
            }
            self.store().set_agent_archived(id, at).await?;
            let agent = self.store().get_agent(&AgentKey::Id(id)).await?;
            publish(
                &self.inner.bus,
                EventKind::AgentUpdated {
                    agent: agent.clone(),
                },
            )
            .await;
            if id == result.id {
                result = agent;
            }
        }
        if !archived && let Some(why) = self.cannot_carry_on(&result).await {
            publish(
                &self.inner.bus,
                EventKind::AgentWarning {
                    id: result.id,
                    message: format!(
                        "对话记录恢复了，但{why}：下一条消息会开新会话，不带原来的上下文"
                    ),
                },
            )
            .await;
        }
        Ok(result)
    }

    /// Why the agent's next session will not carry on its last conversation, when it had
    /// one: its driver resumes no session, or the place it could resume in is gone.
    async fn cannot_carry_on(&self, agent: &Agent) -> Option<String> {
        self.store()
            .last_session_id(agent.id)
            .await
            .ok()
            .flatten()?;
        if let Some(why) = agent.context_lost() {
            return Some(why.to_owned());
        }
        let resumes = self.capabilities(agent).await.is_some_and(|c| c.resume);
        (!resumes).then(|| format!("{} 的驱动不能延续会话", agent.name))
    }

    /// The command that carries the session on in its own CLI, in a terminal
    /// (`GET /v1/agents/{key}/resume-command`, [`crate::runtime::resume`]). Runs nothing.
    pub async fn resume_command(
        &self,
        key: &AgentKey,
    ) -> Result<crossagents_api_types::ResumeCommandResponse, CoreError> {
        use crate::runtime::resume;
        let agent = self.store().get_agent(key).await?;
        if is_remote_agent(&agent) {
            let session_id = self.store().last_session_id(agent.id).await?;
            return Ok(crossagents_api_types::ResumeCommandResponse {
                command: None,
                unavailable: Some(
                    "该会话运行在远程节点上，暂不支持在中心生成本机终端恢复命令".into(),
                ),
                session_id,
                cwd: agent.cwd.display().to_string(),
                shell: String::new(),
                env: Vec::new(),
                notes: Vec::new(),
            });
        }
        let resolved = self
            .inner
            .plugins
            .driver(&agent.plugin, agent.driver.as_deref())
            .ok();
        let kind = resolved.as_ref().map(|r| r.driver.kind());
        let resumes = self.capabilities(&agent).await.is_some_and(|c| c.resume);
        let session_id = self.store().last_session_id(agent.id).await?;
        let program = match &resolved {
            Some(r) => r
                .driver
                .cli_status()
                .await
                .and_then(|s| s.located)
                .map(|l| l.argv),
            None => None,
        };
        // The account's environment, as the session gets it; `resume::build` keeps only the
        // config directories and proxies of it.
        let mut env = match &self.inner.setup {
            Some(setup) => setup.environment(&agent).await.unwrap_or_default(),
            _ => Vec::new(),
        };
        if !env
            .iter()
            .any(|(k, _)| crossagents_drivers::process::is_proxy_env_key(k))
        {
            env.extend(resume::proxy_env(kind));
        }
        let session_file = match (kind, &session_id) {
            (Some(kind), Some(id)) => resume::claude_config_dir(kind, &env)
                .and_then(|dir| resume::find_session_file(&dir, id)),
            _ => None,
        };
        let facts = resume::Facts {
            name: agent.name.clone(),
            kind,
            resumes,
            session_id,
            context_lost: agent.context_lost().map(str::to_owned),
            cwd_exists: agent.cwd.is_dir(),
            moved_away: agent.archived_at.is_some() && agent.cwd != agent.home(),
            cwd: agent.cwd.clone(),
            program,
            env,
            inherited: crossagents_core::inherited_account_env_keys(),
            live: self.is_live(agent.id).await,
            session_file,
        };
        Ok(resume::build(&facts, resume::Shell::here()))
    }

    /// Drops the [`crossagents_core::CONTEXT_LOST`] mark once a new session has opened.
    pub(super) async fn forget_lost_context(&self, agent: AgentId) {
        self.forget_mark(agent, crossagents_core::CONTEXT_LOST)
            .await;
    }

    /// Drops one of the agent's session marks (`key` in its config) once a session has opened.
    pub(super) async fn forget_mark(&self, agent: AgentId, key: &str) {
        let Ok(mut record) = self.store().get_agent(&AgentKey::Id(agent)).await else {
            return;
        };
        if let Some(config) = record.config.as_object_mut() {
            config.remove(key);
        }
        if let Err(err) = self
            .store()
            .update_agent_config(agent, &record.config)
            .await
        {
            tracing::warn!(%agent, key, error = %err, "cannot clear a session mark");
        }
    }
}
