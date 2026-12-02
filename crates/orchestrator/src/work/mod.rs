//! A conversation turning into a Work: the agent proposes it with
//! `work_start`, the person starts it or declines with the card that puts in front of them.
//! Opening a branch and a worktree is something the person sees, so the agent never does it
//! on its own.
//! `run_next` continues an existing work group immediately from the person's new request;
//! a run that has no group yet gets the one that carries it on.

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, CoreError, EventKind, HumanAction, HumanItem, HumanItemKind, HumanItemStatus,
    LandPolicy, PlanApproval, Run, RunConfig, RunPolicy, RunStatus, Work, WorkId,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::{NewRun, Orchestrator, first_line};


mod round;
#[cfg(test)]
mod tests;

/// The card's answers: the first starts the Work.
const START: &str = "开始";
const DECLINE: &str = "不用";

/// Added to a Work card when the run its lead ended never landed.
const UNLANDED: &str = "上一个 run 还没落地，新 Work 从 ";

/// The person's request as the card shows it: the detail without what the card says about
/// the run before it, which is for the person, not part of the brief.
fn brief_of(item: &HumanItem) -> String {
    let detail = item.detail.clone().unwrap_or_else(|| item.text.clone());
    match detail.find(UNLANDED) {
        Some(at) => detail[..at].trim_end().to_owned(),
        None => detail,
    }
}

impl Orchestrator {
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
            if agent.id == work.lead {
                return Err(CoreError::Conflict(format!(
                    "{} leads this work group and cannot be on its team",
                    agent.name
                )));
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

    /// The group an agent leads, if any (the latest, when it has led several).
    pub(crate) async fn work_led_by(&self, lead: AgentId) -> Result<Option<Work>, CoreError> {
        Ok(self
            .store()
            .list_works()
            .await?
            .into_iter()
            .find(|w| w.lead == lead))
    }

    /// Whether the agent is on some group's team (and so a teammate, not a conversation of
    /// its own).
    pub(crate) async fn is_teammate(&self, agent: AgentId) -> bool {
        self.store()
            .list_works()
            .await
            .is_ok_and(|works| works.iter().any(|w| w.team.contains(&agent)))
    }

    /// Puts `agent` on the group's team (and the latest round's, when there is one).
    pub(crate) async fn add_to_work_team(
        &self,
        id: WorkId,
        agent: AgentId,
    ) -> Result<(), CoreError> {
        let _work_guard = self.lock_card(&format!("work:{id}")).await;
        let mut work = self.store().get_work(id).await?;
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

    /// The parent's next message carries this result; recording it never wakes the parent.
    pub(crate) async fn tell_origin_later(&self, run: &Run) {
        let Some(parent) = run.origin_chat_id.filter(|id| *id != run.planner) else {
            return;
        };
        let status = match run.status {
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            _ => return,
        };
        let result = first_line(
            run.summary.as_deref().or(run.note.as_deref()).unwrap_or(""),
            240,
        );
        let landing = match &run.landed {
            Some(landed) => format!("landed on {} ({})", run.base_branch, landed.reference),
            None => format!("not landed; run branch: {}", run.branch),
        };
        let line = format!(
            "CrossAgents work result: \"{}\" (run {}) {status}. {result} {landing}.",
            first_line(&run.title, 90),
            run.id,
        );
        self.tell_quietly(parent, &format!("run:{}", run.id), &line)
            .await;
    }

    pub(crate) async fn work_start(
        &self,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            request: String,
            #[serde(default)]
            title: Option<String>,
            /// The caller saying it means a Work of its own, not the next round of the work
            /// group it already leads: the one way past the check below.
            #[serde(default)]
            separate: bool,
        }
        let a: A = crate::tools::args(input)?;
        if a.request.trim().is_empty() {
            return Err(CoreError::Conflict("the request is empty".into()));
        }
        if let Some(run) = self
            .store()
            .list_runs()
            .await?
            .into_iter()
            .find(|r| r.planner == caller.id && !r.status.is_terminal())
        {
            return Err(CoreError::Conflict(format!(
                "you lead run {} already: work there (task_create, plan_submit) instead",
                run.id
            )));
        }
        // A lead whose round ended keeps `work_start`, but has to say it means a Work of its
        // own: the next round of the group it is in belongs to `run_next`. The hub does not
        // judge which one the person's words are — it only makes the
        // choice explicit, and `separate` is how the caller states it.
        if !a.separate
            && let Some((run, _)) = self.run_of(caller.id).await?
            && run.planner == caller.id
            && run.status.is_terminal()
            && let Some(work) = run.work_id
        {
            return Err(CoreError::Conflict(format!(
                "you are in work group {work}: to carry on there call run_next \
                 instead; if the person really asked for a separate, independent \
                 Work, call work_start again with separate: true"
            )));
        }
        if !self.workspaces.versioned(&caller.cwd).await {
            return Err(CoreError::Conflict(format!(
                "{} is not a git repository, so there is no branch to work on: do the work here",
                caller.cwd.display()
            )));
        }
        // A retried proposal (one still open) is the same card.
        if let Some(same) = self
            .store()
            .list_human_items(true)
            .await?
            .into_iter()
            .find(|i| i.from == caller.id && i.action == Some(HumanAction::Work))
        {
            return Ok(json!({ "card_id": same.id, "repeated": true }));
        }
        let title = a
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| first_line(&a.request, 60));
        let mut detail = a.request;
        // The run this lead ended did not land: the new one starts from the base branch,
        // without that run's changes. Landing is the person's call, so the card says it
        // rather than merging the old branch in on its own.
        if let Some(old) = self.unlanded_home_of(caller).await? {
            detail.push_str(&format!(
                "\n\n{UNLANDED}{} 开始，不包含它的改动。",
                old.base_branch
            ));
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let item = HumanItem {
            id: format!("w-{}", &id[..10]),
            detail: Some(detail),
            kind: HumanItemKind::Question,
            from: caller.id,
            run_id: None,
            task_id: None,
            text: title,
            options: vec![START.into(), DECLINE.into()],
            default: None,
            timeout_at: None,
            status: HumanItemStatus::Open,
            answer: None,
            answered_at: None,
            action: Some(HumanAction::Work),
            created_at: Utc::now(),
        };
        self.store().put_human_item(&item).await?;
        self.publish(EventKind::HumanAsked { item: item.clone() })
            .await;
        Ok(json!({
            "card_id": item.id,
            "next": "The person sees your proposal with 开始 / 不用. End your turn; you are told which they chose."
        }))
    }

    /// The last run `caller` led in its workspace, when it ended without landing: a new Work
    /// starts from the base branch again, and does not carry that run's changes.
    async fn unlanded_home_of(
        &self,
        caller: &Agent,
    ) -> Result<Option<crossagents_core::Run>, CoreError> {
        // Newest first.
        let last = self.store().list_runs().await?.into_iter().find(|r| {
            (r.planner == caller.id || r.origin_chat_id == Some(caller.id))
                && r.repo == caller.home()
                && !r.leads_in_place()
        });
        Ok(last.filter(|r| r.status.is_terminal() && r.landed.is_none()))
    }

    /// The person's answer to a proposed Work; `None` when they closed the card.
    pub(crate) async fn work_decided(
        &self,
        item: &mut HumanItem,
        answer: Option<&str>,
    ) -> Result<(), CoreError> {
        if answer != Some(START) {
            // A fact for its next message, not an instruction: declining a branch neither
            // cancels the request nor asks for it to be done here now.
            let line = format!(
                "The person did not accept your proposed Work \"{}\", so no run was created. What to do next is up to the person's next message.",
                first_line(&item.text, 90)
            );
            self.tell_quietly(item.from, &format!("work:{}", item.id), &line)
                .await;
            return Ok(());
        }
        let proposer = item.from;
        let agent = self
            .store()
            .get_agent(proposer)
            .await?;
        let deadline = tokio::time::Instant::now() + self.round_wait_limit();
        loop {
            let busy = tokio::time::timeout_at(deadline, self.host.is_busy(proposer))
                .await
                .map_err(|_| {
                    CoreError::Busy(
                        "timed out waiting for the proposer to finish answering and become idle"
                            .into(),
                    )
                })?;
            if !busy {
                break;
            }
            tokio::time::timeout_at(
                deadline,
                tokio::time::sleep(std::time::Duration::from_millis(100)),
            )
            .await
            .map_err(|_| {
                CoreError::Busy(
                    "timed out waiting for the proposer to finish answering and become idle".into(),
                )
            })?;
        }
        // The proposer's workspace, wherever it works now; the run starts from the current
        // branch there.
        let (repo, base_branch) = (agent.home().to_path_buf(), None);
        let mut run = self
            .create_run_with_choice(
                NewRun {
                    origin_chat_id: Some(proposer),
                    request: brief_of(item),
                    title: Some(item.text.clone()),
                    planner: proposer,
                    repo: Some(repo),
                    base_branch,
                    // A run proposed from a conversation gets a checkout of its own: the
                    // conversation stays where the person has it.
                    lead_place: crossagents_core::LeadPlace::Worktree,
                    attachments: Vec::new(),
                    config: RunConfig {
                        worker: proposer,
                        reviewer: None,
                        auto_approve: false,
                        max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
                        team: Vec::new(),
                        // The person said go on doing it, not on how: the lead writes what each
                        // session must do, and the person approves that plan and picks the model
                        // for every task before anything starts. Landing
                        // stays automatic unless they pick 我审批 on the plan.
                        policy: RunPolicy {
                            plan_approval: PlanApproval::Required,
                            land: LandPolicy::Auto,
                            ..RunPolicy::default()
                        },
                    },
                },
                Some(true),
                false,
            )
            .await?;
        // The work group this Work starts: its next rounds call run_next from the lead.
        self.work_of_run(&mut run).await?;
        item.run_id = Some(run.id);
        self.store().put_human_item(item).await?;
        self.tell_origin_started(&run).await;
        Ok(())
    }

    /// The source chat hears that its Work started with its next message, without a turn of
    /// its own just to acknowledge it. It shares the run's topic with the closing result, so
    /// the newest state is what it reads; a run that already ended gets its result written
    /// again after this, since that one is written only once the run is saved as ended
    pub(crate) async fn tell_origin_started(&self, run: &Run) {
        let Some(parent) = run.origin_chat_id.filter(|id| *id != run.planner) else {
            return;
        };
        let lead = match self.store().get_agent(run.planner).await {
            Ok(lead) => lead.name,
            Err(_) => run.planner.to_string(),
        };
        let line = format!(
            "CrossAgents work started: \"{}\" (run {}), led by {lead} on branch {}, from your brief. This conversation stays as it is; the Work goes on there.",
            first_line(&run.title, 90),
            run.id,
            run.branch
        );
        self.tell_quietly(parent, &format!("run:{}", run.id), &line)
            .await;
        match self.store().get_run(run.id).await {
            Ok(now) if now.status.is_terminal() => self.tell_origin_later(&now).await,
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(run = %run.id, error = %err, "cannot recheck the run after its start notice")
            }
        }
    }

    /// A notice kept for the agent's next message. Never falls back to waking it: the GUI
    /// shows the same fact.
    async fn tell_quietly(&self, agent: AgentId, topic: &str, line: &str) {
        if let Err(err) = self.host.tell_later(agent, topic, line).await {
            tracing::warn!(%agent, topic, error = %err, "cannot keep a notice for the agent's next message");
        }
    }
}
