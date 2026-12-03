use std::path::Path;

use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, EventKind, RESUME_SESSION, SEGMENT_HOME, SegmentHome,
    SegmentPlan, SegmentSession,
};

use super::{Control, NEW_SESSION, Runtime, publish, set_status};

impl Runtime {
    /// Stops an idle live session before moving the agent, or fails with `Busy` if a turn or
    /// queued message is waiting. Caller holds `agent_lock(agent.id)`.
    async fn stop_idle_for_move(&self, agent: &Agent) -> Result<(), CoreError> {
        if self.carried_waiting(agent.id).await {
            return Err(CoreError::Busy(format!(
                "messages are waiting for {}",
                agent.name
            )));
        }
        let live = {
            let mut live = self.inner.live.lock().await;
            match live.get(&agent.id) {
                Some(l) => match l.inbox.busy_with(&agent.name) {
                    Some(why) => return Err(CoreError::Busy(why)),
                    None => live.remove(&agent.id),
                },
                None => None,
            }
        };
        if let Some(live) = live {
            self.revoke_credential(live.credential.as_deref()).await;
            live.session.shutdown().await;
            let _ = live.control.send(Control::Stopped);
            set_status(&self.inner.bus, agent.id, AgentStatus::Stopped).await;
        }
        self.inner.going_home.lock().await.remove(&agent.id);
        Ok(())
    }

    /// Moves the agent to work in `dir`: an idle session's process
    /// stops, and the session resumes there, with its conversation. Busy while a turn runs
    /// or a message waits: what was asked of it is not cut off, nor put behind the move.
    /// With `carry` the session resumes right away and failing to is an error (it is not
    /// replaced by a new one); without, it resumes with its next message, as any start does.
    pub(crate) async fn place(&self, id: AgentId, dir: &Path, carry: bool) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(id).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        self.stop_idle_for_move(&agent).await?;
        if agent.cwd != dir {
            self.store().update_agent_cwd(agent.id, dir).await?;
        }
        // Back in its workspace after a segment: its own conversation, model and account
        // are put back with it.
        if dir == agent.home() {
            self.end_segment(&agent).await?;
        }
        let agent = self.store().get_agent(agent.id).await?;
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        if carry && self.store().last_session_id(agent.id).await?.is_some() {
            self.open(&agent, true).await?;
        }
        Ok(agent)
    }

    /// Moves the teammate into `dir` for a segment of its life (a task): `plan` says which
    /// CLI session it works in and what it runs on, and what it goes back to is kept in its
    /// config until [`Self::place`] sends it home. Busy while a turn runs or a message waits,
    /// as `place` is. A new session opens with its first message; one that is resumed (its
    /// own conversation, or the task's session rejoined) opens now, and failing to is an
    /// error, never a new session. Begun again while in a segment (a rejoin), it keeps what
    /// the first one recorded to go back to.
    pub(crate) async fn begin_segment(
        &self,
        id: AgentId,
        dir: &Path,
        plan: &SegmentPlan,
    ) -> Result<Agent, CoreError> {
        let agent = self.store().get_agent(id).await?;
        let lock = self.agent_lock(agent.id).await;
        let _guard = lock.lock().await;
        self.stop_idle_for_move(&agent).await?;
        // Read again after the live session went: it may have written the record meanwhile.
        let mut record = self.store().get_agent(agent.id).await?;
        if !record.config.is_object() {
            record.config = serde_json::json!({});
        }
        let own_session = !matches!(plan.session, SegmentSession::Keep);
        let last = self.store().last_session_id(agent.id).await?;
        let Some(config) = record.config.as_object_mut() else {
            return Err(CoreError::Storage(
                "agent config is not a JSON object".into(),
            ));
        };
        // What it goes back to: noted once, when the segment first changes something, and
        // added to when a later part of the same segment (a rejoin, another account) does.
        let mut home = config
            .get(SEGMENT_HOME)
            .and_then(|v| serde_json::from_value::<SegmentHome>(v.clone()).ok());
        if home.is_none() && own_session {
            home = Some(SegmentHome {
                own_session: true,
                // A next session that was marked to start clean stays clean at the end.
                session: if config.contains_key(NEW_SESSION) {
                    None
                } else {
                    config
                        .get(RESUME_SESSION)
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                        .or(last)
                },
                ..SegmentHome::default()
            });
        }
        if plan.overrides_setup() && home.is_none() {
            home = Some(SegmentHome::default());
        }
        if let Some(home) = home.as_mut() {
            if plan.model.is_some() && !home.model_set {
                home.model_set = true;
                home.model = record.model.clone();
            }
            if plan.effort.is_some() && !home.effort_set {
                home.effort_set = true;
                home.effort = config
                    .get("effort")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
            if plan.account.is_some() && !home.account_set {
                home.account_set = true;
                home.account = config
                    .get("account")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
            config.insert(
                SEGMENT_HOME.into(),
                serde_json::to_value(&*home).map_err(|e| {
                    CoreError::Storage(format!("cannot serialize segment home: {e}"))
                })?,
            );
        }
        match &plan.session {
            SegmentSession::New => {
                config.remove(RESUME_SESSION);
                config.insert(NEW_SESSION.into(), serde_json::json!(true));
            }
            SegmentSession::Resume(id) => {
                config.remove(NEW_SESSION);
                config.insert(RESUME_SESSION.into(), serde_json::json!(id));
            }
            SegmentSession::Keep => {}
        }
        if let Some(effort) = &plan.effort {
            config.insert("effort".into(), effort.clone().into());
        }
        if let Some(account) = &plan.account {
            config.insert("account".into(), account.clone().into());
        }
        if plan.model.is_some() {
            self.store()
                .update_agent_model(agent.id, plan.model.as_deref())
                .await?;
        }
        self.store()
            .update_agent_config(agent.id, &record.config)
            .await?;
        if agent.cwd != dir {
            self.store().update_agent_cwd(agent.id, dir).await?;
        }
        let agent = self.store().get_agent(agent.id).await?;
        publish(
            &self.inner.bus,
            EventKind::AgentUpdated {
                agent: agent.clone(),
            },
        )
        .await;
        let resumes = match &plan.session {
            SegmentSession::New => false,
            SegmentSession::Resume(_) => true,
            SegmentSession::Keep => self.store().last_session_id(agent.id).await?.is_some(),
        };
        if resumes {
            self.open(&agent, true).await?;
        }
        Ok(agent)
    }

    /// The segment of `agent` ended and it is back in its workspace: its own conversation,
    /// model, effort and account come back, and the next session it opens is its own, not
    /// the segment's. Does nothing for an agent that is in no segment.
    async fn end_segment(&self, agent: &Agent) -> Result<(), CoreError> {
        let Some(home) = agent
            .config
            .get(SEGMENT_HOME)
            .and_then(|v| serde_json::from_value::<SegmentHome>(v.clone()).ok())
        else {
            return Ok(());
        };
        let mut config = agent.config.clone();
        if let Some(map) = config.as_object_mut() {
            map.remove(SEGMENT_HOME);
            if home.own_session {
                match &home.session {
                    Some(id) => {
                        map.remove(NEW_SESSION);
                        map.insert(RESUME_SESSION.into(), serde_json::json!(id));
                    }
                    None => {
                        map.remove(RESUME_SESSION);
                        map.insert(NEW_SESSION.into(), serde_json::json!(true));
                    }
                }
            }
            for (set, key, value) in [
                (home.effort_set, "effort", &home.effort),
                (home.account_set, "account", &home.account),
            ] {
                if !set {
                    continue;
                }
                match value {
                    Some(v) => {
                        map.insert(key.into(), v.clone().into());
                    }
                    None => {
                        map.remove(key);
                    }
                }
            }
        }
        if home.model_set && home.model != agent.model {
            self.store()
                .update_agent_model(agent.id, home.model.as_deref())
                .await?;
        }
        self.store().update_agent_config(agent.id, &config).await
    }
}
