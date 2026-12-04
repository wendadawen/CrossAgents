//! Work-group membership and successive rounds.

use chrono::Utc;
use crossagents_core::{AgentId, CoreError, EventKind, Run, RunStatus, Work, WorkId};

use crate::engine::Orchestrator;

mod round;
#[cfg(test)]
mod tests;

impl Orchestrator {
    /// Records the user's choice under the same lock as roster changes and round creation.
    pub async fn set_work_permission(
        &self,
        id: WorkId,
        permission: crossagents_core::driver::TeamPermission,
    ) -> Result<Work, CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        let mut work = self.store().get_work(id).await?;
        if work.archived_at.is_some() {
            return Err(CoreError::Conflict("restore the work group first".into()));
        }
        for member in &work.team {
            if *member == work.lead || self.store().team_work(*member).await? != Some(work.id) {
                return Err(CoreError::Conflict("worker is outside this work group".into()));
            }
            let agent = self.store().get_agent(*member).await?;
            crate::approval::validate_team_permission(&agent, permission)?;
        }
        work.team_permission = Some(permission);
        work.updated_at = Utc::now();
        self.store().update_work(&work).await?;
        self.publish(EventKind::WorkUpdated { work: work.clone() }).await;
        Ok(work)
    }

    pub async fn set_work_archived(
        &self,
        id: WorkId,
        archived_at: Option<chrono::DateTime<Utc>>,
    ) -> Result<Work, CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        self.store().archive_work(id, archived_at).await
    }

    pub async fn rename_work(&self, id: WorkId, title: String) -> Result<Work, CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        let mut work = self.store().get_work(id).await?;
        work.title = title;
        work.updated_at = Utc::now();
        self.store().update_work(&work).await?;
        self.publish(EventKind::WorkUpdated { work: work.clone() }).await;
        Ok(work)
    }

    /// Sets the team of a work group: the latest round's `config.team` (an open round uses it
    /// at once; an ended one hands it to the next round, which copies its config). `members`
    /// are the whole team, in order; at least one, each existing and not archived, and never
    /// the group's lead. The default worker is `worker` when it is a member, else stays as it
    /// was when still a member, else the first member. A removed teammate's running task goes
    /// on; it only gets no new one. An open round's lead hears who is on the team now and any
    /// scheduling runs asynchronously in the background so this call returns immediately.
    pub async fn set_work_team(
        &self,
        id: WorkId,
        members: Vec<AgentId>,
        worker: Option<AgentId>,
    ) -> Result<Work, CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        let mut work = self.store().get_work(id).await?;
        if work.archived_at.is_some() || self.store.team_work(work.lead).await? != Some(work.id) {
            return Err(CoreError::Conflict("the work group has no active lead".into()));
        }
        let mut team: Vec<AgentId> = Vec::new();
        for member in members {
            if !team.contains(&member) {
                team.push(member);
            }
        }
        if team.is_empty() {
            return Err(CoreError::Conflict("a team needs at least one member".into()));
        }
        for member in &team {
            let agent = self.store().get_agent(*member).await?;
            if self.store().session_domain(*member).await? != crossagents_core::SessionDomain::Team {
                return Err(CoreError::Conflict("solo sessions cannot join a work group".into()));
            }
            if agent.id == work.lead {
                return Err(CoreError::Conflict(format!(
                    "{} leads this work group and cannot be on its team",
                    agent.name
                )));
            }
            if let Some(permission) = work.team_permission {
                crate::approval::validate_team_permission(&agent, permission)?;
            }
            if agent.archived_at.is_some() {
                return Err(CoreError::Conflict(format!(
                    "{} is archived and cannot be on the team",
                    agent.name
                )));
            }
        }
        work.team = team.clone();
        work.updated_at = Utc::now();
        self.store().update_work(&work).await?;
        self.publish(EventKind::WorkUpdated { work: work.clone() })
            .await;
        // A group with no round yet has only this team; one with rounds hands it to the
        // latest, which an open round uses at once and the next one copies.
        let Some(latest) = self
            .store()
            .list_runs()
            .await?
            .into_iter()
            .find(|r| r.work_id == Some(id))
        else {
            return Ok(work);
        };
        let mut needs_background = true;
        if let Some(_guard) = self.try_lock(latest.id).await {
            let mut run = self.store().get_run(latest.id).await?;
            Self::apply_team_to_run(&mut run, &team, worker);
            self.store().update_run(&run).await?;
            needs_background = !run.status.is_terminal();
        }
        if needs_background && let Some(this) = self.weak_self.upgrade() {
            let run_id = latest.id;
            tokio::spawn(async move {
                this.sync_and_schedule_work_team(id, run_id, team, worker)
                    .await;
            });
        }
        Ok(work)
    }

    fn apply_team_to_run(run: &mut Run, team: &[AgentId], worker: Option<AgentId>) {
        run.config.worker = match worker {
            Some(w) if team.contains(&w) => w,
            _ if team.contains(&run.config.worker) => run.config.worker,
            _ => team.first().copied().unwrap_or(run.config.worker),
        };
        run.config.team = team.to_vec();
        run.updated_at = Utc::now();
    }

    async fn sync_and_schedule_work_team(
        &self,
        work_id: WorkId,
        run_id: crossagents_core::RunId,
        fallback_team: Vec<AgentId>,
        worker: Option<AgentId>,
    ) {
        let _guard = self.lock(run_id).await;
        let work = match self.store().get_work(work_id).await {
            Ok(work) => work,
            Err(err) => {
                tracing::warn!(work = %work_id, error = %err, "cannot reload work after team update");
                return;
            }
        };
        let mut run = match self.store().get_run(run_id).await {
            Ok(run) => run,
            Err(err) => {
                tracing::warn!(work = %work_id, run = %run_id, error = %err, "cannot reload run after team update");
                return;
            }
        };
        let effective_team = if work.team.is_empty() {
            fallback_team
        } else {
            work.team
        };
        if run.config.team != effective_team
            || worker.is_some_and(|w| effective_team.contains(&w) && run.config.worker != w)
        {
            Self::apply_team_to_run(&mut run, &effective_team, worker);
            if let Err(err) = self.store().update_run(&run).await {
                tracing::warn!(work = %work_id, run = %run.id, error = %err, "cannot persist run team update");
                self.publish(EventKind::AgentWarning {
                    id: run.planner,
                    message: format!("Cannot update team on run {}: {err}", run.id),
                })
                .await;
                return;
            }
        }
        if run.status.is_terminal() {
            return;
        }
        let mut names = Vec::new();
        for member in &run.config.team {
            if let Ok(agent) = self.store().get_agent(*member).await {
                names.push(if *member == run.config.worker {
                    format!("{} (default)", agent.name)
                } else {
                    agent.name
                });
            }
        }
        self.notice(
            run.planner,
            &format!("run:{}:team", run.id),
            &format!(
                "The team changed: now {}. Each teammate does one task at a time, so at most {} task(s) run at once; a task with no assignee goes to whoever is idle. A removed teammate finishes the task they are on and gets no new one.",
                names.join(", "),
                run.config.team.len()
            ),
            crossagents_core::NoticeClass::Batch,
        )
        .await;
        if run.status == RunStatus::Running
            && let Err(err) = self.schedule(&mut run).await
        {
            tracing::warn!(
                work = %work_id,
                run = %run.id,
                error = %err,
                "cannot schedule run after team update"
            );
            self.publish(EventKind::AgentWarning {
                id: run.planner,
                message: format!("Cannot schedule run {} after team update: {err}", run.id),
            })
            .await;
        }
    }

    /// The persisted group an agent leads, if any.
    pub(crate) async fn work_led_by(&self, lead: AgentId) -> Result<Option<Work>, CoreError> {
        let Some(id) = self.store.team_work(lead).await? else {
            return Ok(None);
        };
        let work = self.store.get_work(id).await?;
        Ok((work.lead == lead).then_some(work))
    }

    /// Puts `agent` on the group's team (and the latest round's, when there is one).
    pub(crate) async fn add_to_work_team(
        &self,
        id: WorkId,
        agent: AgentId,
    ) -> Result<(), CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        let mut work = self.store().get_work(id).await?;
        if let Some(permission) = work.team_permission {
            let member = self.store().get_agent(agent).await?;
            crate::approval::validate_team_permission(&member, permission)?;
        }
        if !work.team.contains(&agent) {
            work.team.push(agent);
            work.updated_at = Utc::now();
            self.store().update_work(&work).await?;
            self.publish(EventKind::WorkUpdated { work: work.clone() })
                .await;
        }
        if let Some(latest) = self
            .store()
            .list_runs()
            .await?
            .into_iter()
            .find(|r| r.work_id == Some(id))
        {
            let _guard = self.lock(latest.id).await;
            let mut run = self.store().get_run(latest.id).await?;
            if !run.config.team.contains(&agent) {
                if run.config.team.is_empty() && run.config.worker != run.planner {
                    run.config.team.push(run.config.worker);
                }
                run.config.team.push(agent);
                run.updated_at = Utc::now();
                self.store().update_run(&run).await?;
            }
        }
        Ok(())
    }

}
