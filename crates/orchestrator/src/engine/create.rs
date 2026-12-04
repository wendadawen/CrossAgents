//! Run creation, work-round carryovers, and candidate session/chat discovery.

use std::path::Path;

use chrono::Utc;
use crossagents_core::{
    CoreError, Envelope, EventKind, HumanItemKind, LeadPlace, MessageSource, NoteScope, Run,
    RunId, RunMode, RunStatus, WorkspaceVcs,
};

use crate::brief;

use super::{COPIED_LEAD_NOTE, NewRun, NotReady, Orchestrator, SessionCandidate, first_line, renew_for_round, short};

impl Orchestrator {
    pub async fn create_run_with_choice(
        &self,
        new: NewRun,
        fresh: Option<bool>,
        restore: bool,
    ) -> Result<Run, CoreError> {
        if restore {
            return Err(CoreError::Conflict("new work groups require newly created team sessions".into()));
        }
        if new.request.trim().is_empty() {
            return Err(CoreError::Conflict("the request is empty".into()));
        }
        let planner = self.store.get_agent(new.planner).await?;
        let mut members = vec![new.config.worker];
        members.extend(new.config.reviewer);
        members.extend(new.config.team.iter().copied());
        let mut seen = std::collections::HashSet::new();
        members.retain(|id| *id != planner.id && seen.insert(*id));
        for id in std::iter::once(planner.id).chain(members.iter().copied()) {
            if self.store.session_domain(id).await? != crossagents_core::SessionDomain::Team
                || self.store.team_work(id).await?.is_some()
                || self.store.get_agent(id).await?.archived_at.is_some() {
                return Err(CoreError::Conflict("new work groups require unused team sessions".into()));
            }
        }
        // A new UI supplies a single explicit group choice. Old requests omitted it;
        // only unanimous staged settings are evidence of their original choice.
        let team_permission = if let Some(permission) = new.team_permission {
            for id in &members {
                let agent = self.store.get_agent(*id).await?;
                crate::approval::validate_team_permission(&agent, permission)?;
            }
            Some(permission)
        } else {
            let mut choices = Vec::new();
            for id in &members {
                let agent = self.store.get_agent(*id).await?;
                choices.push(agent.config.get("permission").cloned());
            }
            match choices.first() {
                Some(first) if choices.iter().all(|choice| choice == first) => match first {
                    Some(value) => serde_json::from_value::<crossagents_core::PermissionPolicy>(value.clone())
                        .ok().map(|policy| Some(policy).into()),
                    None => Some(crossagents_core::driver::TeamPermission::Default),
                },
                None => Some(crossagents_core::driver::TeamPermission::Default),
                _ => None,
            }
        };
        let now = Utc::now();
        let work = crossagents_core::Work {
            id: crossagents_core::WorkId::new(),
            title: new.title.as_deref().map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned).unwrap_or_else(|| first_line(&new.request, 60)),
            repo: new.repo.clone().unwrap_or_else(|| planner.home().to_path_buf()),
            lead: planner.id,
            team: members,
            team_permission,
            created_at: now,
            updated_at: now,
            archived_at: None,
        };
        self.store.insert_work(&work).await?;
        self.publish(EventKind::WorkCreated { work: work.clone() }).await;
        self.create_run_for_work(new, fresh, false, Some(work.id)).await

    }

    pub(crate) async fn create_run_for_work(
        &self,
        new: NewRun,
        fresh: Option<bool>,
        restore: bool,
        work_id: Option<crossagents_core::WorkId>,
    ) -> Result<Run, CoreError> {
        self.create_run_for_work_from(new, fresh, restore, work_id, false)
            .await
    }

    pub(crate) async fn create_run_for_work_from(
        &self,
        new: NewRun,
        fresh: Option<bool>,
        restore: bool,
        work_id: Option<crossagents_core::WorkId>,
        from_base: bool,
    ) -> Result<Run, CoreError> {
        self.create_run_for_work_from_checked(new, fresh, restore, work_id, from_base, None)
            .await
    }

    pub(crate) async fn create_run_for_work_from_checked(
        &self,
        new: NewRun,
        fresh: Option<bool>,
        restore: bool,
        work_id: Option<crossagents_core::WorkId>,
        from_base: bool,
        source: Option<(RunId, crossagents_core::AgentId)>,
    ) -> Result<Run, CoreError> {
        for id in std::iter::once(new.planner)
            .chain(std::iter::once(new.config.worker))
            .chain(new.config.reviewer)
            .chain(new.config.team.iter().copied())
        {
            if self.store.session_domain(id).await? != crossagents_core::SessionDomain::Team {
                return Err(CoreError::Conflict("solo sessions cannot join a work group".into()));
            }
        }
        let _work_guard = if let Some(id) = work_id {
            Some(self.lock_card(&format!("work:{id}")).await)
        } else {
            None
        };
        // One read for the whole creation: the work's lock keeps its rounds still.
        let work_runs: Vec<Run> = if work_id.is_some() {
            self.store
                .list_runs()
                .await?
                .into_iter()
                .filter(|r| r.work_id == work_id)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(id) = work_id {
            let work = self.store.get_work(id).await?;
            if work.archived_at.is_some() || work.lead != new.planner {
                return Err(CoreError::Conflict("work group is archived or lead does not match".into()));
            }
            for member in std::iter::once(new.planner)
                .chain(std::iter::once(new.config.worker))
                .chain(new.config.reviewer)
                .chain(new.config.team.iter().copied())
            {
                if self.store.team_work(member).await? != Some(id)
                    || (member != work.lead && !work.team.contains(&member)) {
                    return Err(CoreError::Conflict("session is outside this work group".into()));
                }
            }
            if let Some((source_id, lead)) = source {
                let latest = work_runs.first();
                if work.lead != lead
                    || new.planner != lead
                    || !latest.is_some_and(|run| {
                        run.id == source_id && run.planner == lead && run.status.is_terminal()
                    })
                {
                    return Err(CoreError::Conflict(
                        "the source round or work lead changed while the next round was scheduled"
                            .into(),
                    ));
                }
                let agent = self.store.get_agent(lead).await?;
                if agent.archived_at.is_some()
                    || !self
                        .tools_for(&agent)
                        .await
                        .iter()
                        .any(|tool| tool.name == "run_next")
                {
                    return Err(CoreError::Conflict(
                        "the lead's access changed while the next round was scheduled".into(),
                    ));
                }
            }
            if let Some(open) = work_runs.iter().find(|r| !r.status.is_terminal()) {
                return Err(CoreError::Conflict(format!(
                    "work {id} already has open run {} ({})",
                    open.id, open.title
                )));
            }
        }
        let previous = work_runs.first().cloned();
        let planner = self.store.get_agent(new.planner).await?;
        self.store.get_agent(new.config.worker).await?;
        if let Some(reviewer) = new.config.reviewer {
            self.store.get_agent(reviewer).await?;
        }
        if new.request.trim().is_empty() {
            return Err(CoreError::Conflict("the request is empty".into()));
        }
        // The planner's workspace, not where it works now (a run's checkout, say).
        let repo = new
            .repo
            .clone()
            .unwrap_or_else(|| planner.home().to_path_buf());
        let mut new = new;
        let team = self.gather_team(new.planner, &new.config).await?;
        new.config.team = team.iter().map(|a| a.id).collect();
        // A directory outside version control has its lead and its work in it; a repository
        // follows the person's choice.
        let versioned = self.workspaces.versioned(&repo).await;
        let mode = if versioned {
            match new.lead_place {
                LeadPlace::InPlace => RunMode::in_place(WorkspaceVcs::Git),
                LeadPlace::Worktree => RunMode::worktree(),
            }
        } else {
            RunMode::in_place(WorkspaceVcs::None)
        };
        let base_branch = if let Some(old) = previous.as_ref().filter(|r| r.works_in_checkout()) {
            if !from_base
                && !old.merged_into_base()
                && matches!(old.status, RunStatus::Completed | RunStatus::Failed)
                && self.ws_for(old).has_branch(&old.repo, &old.branch).await
                && self.has_changes(old).await?
            {
                old.branch.clone()
            } else {
                self.round_base(old).await?.0
            }
        } else if !versioned {
            String::new()
        } else if let Some(base) = new.base_branch.clone() {
            base
        } else {
            self.workspaces.current_branch(&repo).await?
        };
        let id = RunId::new();
        let now = Utc::now();
        let mut run = Run {
            origin_chat_id: None,
            work_id,
            continuation: None,
            landed: None,
            summary: None,
            checks: Vec::new(),
            checks_state: None,
            id,
            title: new.title.unwrap_or_else(|| first_line(&new.request, 60)),
            request: new.request,
            planner: planner.id,
            status: RunStatus::Planning,
            config: new.config,
            repo: repo.clone(),
            base_branch: base_branch.clone(),
            branch: if !versioned || mode.lead == LeadPlace::InPlace {
                // In place, the person's own branch is the branch: the hub makes none.
                String::new()
            } else if let Some(old) = &previous {
                format!(
                    "crossagents/{}-round-{}",
                    self.integration_key(old),
                    short(id)
                )
            } else {
                format!("crossagents/{}", short(id))
            },
            mode,
            note: None,
            plan: Vec::new(),
            lead_note: previous.as_ref().and_then(|r| r.lead_note.clone()),
            checks_snapshot: None,
            checks_commit: None,
            nothing_to_land: false,
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at: now,
            updated_at: now,
        };
        if versioned && !run.branch.is_empty() {
            let original = run.branch.clone();
            let mut suffix = 2;
            while self.workspaces.has_branch(&repo, &run.branch).await {
                run.branch = format!("{original}-{suffix}");
                suffix += 1;
            }
        }
        run.config.max_attempts = run.config.max_attempts.max(1);
        // The previous round's checkout can be gone (an explicit cleanup released it): the
        // round still starts from its branch, but cannot reuse that directory.
        let reused = match previous.as_ref().filter(|old| old.works_in_checkout()) {
            Some(old) => tokio::fs::try_exists(self.integration_path(old))
                .await
                .unwrap_or(false),
            None => false,
        };
        if reused {
            // Claim the same session before touching its checkout. No place/copy is needed.
            self.lead_self(&run, &planner, restore, source.is_some())
                .await?;
            if let Err(err) = self
                .switch_round(&self.integration_path(&run), &run.branch, &base_branch)
                .await
            {
                self.store.release_agent(planner.id, run.id).await?;
                return Err(err);
            }
        } else if mode.lead == LeadPlace::Worktree {
            self.ws_for(&run)
                .create(
                    &repo,
                    &run.branch,
                    &base_branch,
                    &self.integration_path(&run),
                )
                .await?;
        }
        // What the project says a fresh checkout needs before anyone works in it
        // (dependencies). A reused checkout and a run whose lead
        // works in the person's own directory are not fresh: nothing to prepare, and nothing
        // of the hub's to run there.
        let setup = if mode.lead == LeadPlace::InPlace || reused {
            None
        } else {
            Some(
                crate::setup::prepare(
                    &self.integration_path(&run),
                    &self.config.worktrees,
                    &self.config.locks,
                    &self.config.tool_dirs,
                )
                .await,
            )
        };
        // The lead works in the run's own checkout: what it changes stays on the run branch
        // until it is landed. In place, it works where it is: the
        // agent itself, claimed as it is, no copy and no move.
        let _dir_guard = if mode.lead == LeadPlace::InPlace {
            // Read the directory's occupancy and record this run in it as one step, so that
            // a second run for the same checkout cannot find it free meanwhile.
            let guard = Some(self.dir_gate(&repo).await);
            self.dir_free(&repo, None).await?;
            guard
        } else {
            None
        };
        let lead = if mode.lead == LeadPlace::InPlace {
            self.claim_in_place(&run, &planner).await
        } else if reused {
            Ok((planner.clone(), false))
        } else if fresh == Some(false) {
            self.lead_self(&run, &planner, restore, source.is_some())
                .await
        } else if fresh == Some(true) {
            self.fresh_lead(&planner, run.id, &self.integration_path(&run))
                .await
        } else {
            self.lead_in(&planner, run.id, &self.integration_path(&run))
                .await
        };
        let (lead, copied) = match lead {
            Ok(lead) => lead,
            Err(err) => {
                if run.works_in_checkout() && !reused {
                    self.remove_integration(&run).await;
                }
                return Err(err);
            }
        };
        if copied && run.config.worker == run.planner {
            run.config.worker = lead.id;
        }
        run.planner = lead.id;
        if copied {
            run.lead_note = Some(COPIED_LEAD_NOTE.into());
        }
        run.delivery = Some(self.project_delivery(&run).await);
        if let Err(err) = self.store.insert_run(&run).await {
            if reused {
                self.store.release_agent(planner.id, run.id).await?;
            } else {
                self.let_go_run(run.id).await;
            }
            return Err(err);
        }
        self.publish(EventKind::RunCreated {
            run: Box::new(run.clone()),
        })
        .await;
        if let Some(id) = work_id {
            let mut work = self.store.get_work(id).await?;
            work.lead = run.planner;
            work.updated_at = Utc::now();
            self.store.update_work(&work).await?;
            self.publish(EventKind::WorkUpdated { work }).await;
        }
        // The request is the person's; the roster and ids are facts the lead needs.
        let mut sessions = self.sessions_section(&run.repo, run.planner).await;
        let rounds: Vec<_> = work_runs
            .into_iter()
            .filter(|r| r.id != run.id)
            .take(5)
            .collect();
        sessions.push_str(&brief::previous_rounds(&rounds));
        let checkout = self.integration_path(&run);
        let env = crate::workspace::worktree_run_env(&self.config.worktrees, &checkout)
            .ok()
            .flatten();
        // A round the lead started itself is not a message from the person: what they said is
        // already in the conversation.
        let kickoff_from = if source.is_some() {
            MessageSource::Orchestrator {
                run_id: run.id,
                task_id: None,
            }
        } else {
            MessageSource::Human
        };
        // Who is on a task now, so the lead sees who is idle.
        let busy = self.current_tasks().await.unwrap_or_default();
        let checks_dir = checkout.clone();
        let checks = tokio::task::spawn_blocking(move || crate::project::run_checks(&checks_dir))
            .await
            .unwrap_or_else(|e| Err(format!("cannot read project checks: {e}")));
        let machine = crate::machine::current_async().await;
        let mut kickoff_text = brief::kickoff_with(
            &run,
            brief::KickoffContext {
                team: &team,
                default_worker: run.config.worker,
                checks: &checks,
                env: env.as_ref(),
                sessions: &sessions,
                busy: &busy,
            },
            &machine,
        );
        // A round the lead asked for starts from its previous round's handoff: the facts a new
        // session starts from, read from the hub's records (brief::handoff).
        if let Some((previous, _)) = source {
            let handoff = match self.carryover(previous).await {
                Ok(carry) => brief::handoff(&run.request, &carry),
                Err(err) => format!(
                    "\n\nHandoff: the hub could not read round {previous}'s records ({err}); look at it before you continue."
                ),
            };
            kickoff_text.push_str(&handoff);
        }
        // A checkout the hub could not prepare says so in the kickoff, not only in a log
        if let Some(note) = setup.as_ref().and_then(crate::setup::Prepared::note) {
            kickoff_text.push_str("\n\n");
            kickoff_text.push_str(&note);
        }
        let kickoff = Envelope {
            attachments: new.attachments,
            ..Envelope::new(kickoff_from, kickoff_text)
        };
        let host = self.host.clone();
        let lead = run.planner;
        // A round the lead asked for opens a new session. The lead is idle when the round
        // starts from a scheduled run_next; in the direct path the turn that asked is still
        // running, so the renewal waits for it. Subscribed before the spawn, so no turn end is
        // missed between the two.
        let renewal = (source.is_some() || planner.status != crossagents_core::AgentStatus::Stopped)
            .then(|| (self.bus.subscribe(), self.round_wait_limit()));
        tokio::spawn(async move {
            if let Some((events, limit)) = renewal {
                let _ = renew_for_round(host.as_ref(), events, lead, limit).await;
            }
            if let Err(err) = host.send_envelope(lead, kickoff, false).await {
                tracing::warn!(agent = %lead, error = %err, "cannot deliver the kickoff");
            }
        });
        Ok(run)
    }

    async fn switch_round(&self, path: &Path, branch: &str, base: &str) -> Result<(), CoreError> {
        if !self.workspaces.uncommitted(path).await?.is_empty() {
            return Err(CoreError::Conflict("the retained checkout has uncommitted changes; commit them on the previous round before starting the next round".into()));
        }
        self.workspaces.create_branch(path, branch, base).await
    }

    /// What a round handed on from `previous` carries (`brief::handoff`): its records, and the
    /// team's constraints as the team note holds them.
    async fn carryover(&self, previous: RunId) -> Result<brief::Carryover, CoreError> {
        let mut previous = self.store.get_run(previous).await?;
        previous.delivery = Some(self.project_delivery(&previous).await);
        let constraints = self
            .store
            .get_note(NoteScope::Team, None, previous.work_id, brief::CONSTRAINTS_NOTE)
            .await?
            .map(|note| note.text);
        // Open questions only: a notice is for reading, and nothing waits on it.
        let waiting = self
            .human_items(true)
            .await?
            .into_iter()
            .filter(|item| item.run_id == Some(previous.id) && item.kind == HumanItemKind::Question)
            .map(|item| item.text)
            .collect();
        Ok(brief::Carryover {
            previous,
            constraints,
            waiting,
        })
    }

    /// Workspace sessions in recent-use order, with advisory availability for a lead.
    pub async fn session_candidates(
        &self,
        repo: &Path,
    ) -> Result<Vec<SessionCandidate>, CoreError> {
        let mut result = Vec::new();
        let needs_move = self.workspaces.versioned(repo).await;
        for s in self.workspace_sessions(repo, None).await? {
            // What blocks use comes first, so a session that is both busy and archived reads
            // as busy: restoring it would not help.
            let reason = if s.busy_with.is_some() {
                Some(NotReady::Busy)
            } else if needs_move && !self.host.can_move(&s.agent).await {
                Some(NotReady::CannotMove)
            } else if s.agent.archived_at.is_some() {
                Some(NotReady::Archived)
            } else {
                None
            };
            result.push(SessionCandidate {
                agent: s.agent,
                state: s.state.to_owned(),
                busy_with: s.busy_with,
                last_execution: s.last,
                reason,
            });
        }
        Ok(result)
    }

    /// The standalone chats, each in its own directory under `chats`, newest first: where
    /// "carry on that chat" is picked from when no workspace is chosen. A chat never moves,
    /// so only a run holding it or its archive stands in the way.
    pub async fn chat_candidates(&self, chats: &Path) -> Result<Vec<SessionCandidate>, CoreError> {
        let mut result = Vec::new();
        for agent in self.store.list_agents().await? {
            if !agent.home().starts_with(chats) {
                continue;
            }
            let claim = self.store.claim_of(agent.id).await?;
            let busy_with = match &claim {
                Some(claim) => Some(self.held_by(&agent, claim).await),
                None => None,
            };
            let (state, reason) = match (&busy_with, agent.archived_at) {
                (Some(_), _) => ("busy", Some(NotReady::Busy)),
                (None, Some(_)) => ("archived", Some(NotReady::Archived)),
                (None, None) => ("idle", None),
            };
            result.push(SessionCandidate {
                agent,
                state: state.to_owned(),
                busy_with,
                last_execution: None,
                reason,
            });
        }
        result.sort_by_key(|c| std::cmp::Reverse(c.agent.created_at));
        Ok(result)
    }
}
