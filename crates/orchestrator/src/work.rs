//! A conversation turning into a Work: the agent proposes it with
//! `work_start`, the person starts it or declines with the card that puts in front of them.
//! Opening a branch and a worktree is something the person sees, so the agent never does it
//! on its own.
//! `run_next` continues an existing work group immediately from the person's new request;
//! a run that has no group yet gets the one that carries it on.

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, AgentKey, CoreError, EventKind, HumanAction, HumanItem, HumanItemKind,
    HumanItemStatus, LandPolicy, PlanApproval, Run, RunConfig, RunPolicy, RunStatus, Work, WorkId,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::{NewRun, Orchestrator, first_line};

/// Owns a scheduled registration until its background task is dropped, including on
/// panic or cancellation before the task is first polled.
struct ScheduledRoundGuard {
    orchestrator: std::sync::Arc<Orchestrator>,
    key: (WorkId, crossagents_core::RunId),
}

impl Drop for ScheduledRoundGuard {
    fn drop(&mut self) {
        self.orchestrator
            .scheduled_rounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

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
        let work = self.store().get_work(id).await?;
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
            let agent = self.store().get_agent(&AgentKey::Id(*member)).await?;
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
        let mut work = self.store().get_work(id).await?;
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
            _ => team[0],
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
            if let Ok(agent) = self.store().get_agent(&AgentKey::Id(*member)).await {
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
    pub async fn work_led_by(&self, lead: AgentId) -> Result<Option<Work>, CoreError> {
        Ok(self
            .store()
            .list_works()
            .await?
            .into_iter()
            .find(|w| w.lead == lead))
    }

    /// Whether the agent is on some group's team (and so a teammate, not a conversation of
    /// its own).
    pub async fn is_teammate(&self, agent: AgentId) -> bool {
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
                if run.config.team.is_empty()
                    && let Ok(worker) = self
                        .store()
                        .get_agent(&AgentKey::Id(run.config.worker))
                        .await
                    && worker.role != crossagents_core::Role::Planner
                {
                    run.config.team.push(worker.id);
                }
                run.config.team.push(agent);
                run.updated_at = Utc::now();
                self.store().update_run(&run).await?;
            }
        }
        Ok(())
    }

    pub(crate) fn round_wait_limit(&self) -> std::time::Duration {
        #[cfg(test)]
        {
            *self.round_wait_limit.lock().unwrap()
        }
        #[cfg(not(test))]
        {
            std::time::Duration::from_secs(120)
        }
    }

    pub(crate) async fn run_next(
        self: &std::sync::Arc<Self>,
        caller: &Agent,
        input: Value,
    ) -> Result<Value, CoreError> {
        #[derive(Deserialize)]
        struct A {
            title: String,
            request: String,
            from: Option<String>,
        }
        let a: A = crate::tools::args(input)?;
        if a.from.as_deref().is_some_and(|from| from != "base") {
            return Err(CoreError::Conflict("from only accepts base".into()));
        }
        if a.request.trim().is_empty() {
            return Err(CoreError::Conflict("the request is empty".into()));
        }
        let mut run = self
            .run_of(caller.id)
            .await?
            .map(|(r, _)| r)
            .filter(|r| r.planner == caller.id)
            .ok_or_else(|| CoreError::Conflict("run_next requires a run's lead".into()))?;
        if !run.status.is_terminal() {
            return Err(CoreError::Conflict(
                "run_next requires a terminal run; this run is still in progress".into(),
            ));
        }
        // Every run belongs to a work group. One without gets
        // the group that carries it on, so the next round reuses its checkout and branch.
        let work = self.work_of_run(&mut run).await?.id;
        let checkout = self.integration_path(&run);
        if !run.in_place
            && (caller.cwd != checkout || !checkout.exists())
            && self.host.can_move(caller).await
        {
            let key = (work, run.id);
            let scheduled = json!({ "work_id": work, "source_run_id": run.id, "status": "scheduled", "message": "The next round will start after this turn ends and the lead is idle. This schedule is not persistent: if the hub restarts, call run_next again after it restarts." });
            if !self.scheduled_rounds.lock().unwrap().insert(key) {
                return Ok(scheduled);
            }
            let registration = ScheduledRoundGuard {
                orchestrator: self.clone(),
                key,
            };
            let mut events = self.bus.subscribe();
            let this = self.clone();
            let lead = caller.id;
            let wait_limit = self.round_wait_limit();
            tokio::spawn(async move {
                let _registration = registration;
                let mut deadline = tokio::time::Instant::now() + wait_limit;
                // Observe this turn's completion before considering an idle snapshot.
                let ended = tokio::time::timeout_at(deadline, async {
                    loop {
                        match events.recv().await {
                            Ok(event) if matches!(event.kind, EventKind::AgentTurnCompleted { id, .. } if id == lead) => break,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            _ => {}
                        }
                    }
                }).await.is_ok();
                let mut attempted = false;
                let result = if ended {
                    loop {
                        if tokio::time::Instant::now() >= deadline {
                            break Err(CoreError::Busy(
                                "timed out waiting for the lead to become idle".into(),
                            ));
                        }
                        let busy = match tokio::time::timeout_at(deadline, this.host.is_busy(lead))
                            .await
                        {
                            Ok(busy) => busy,
                            Err(_) => {
                                break Err(CoreError::Busy(
                                    "timed out checking whether the lead is idle".into(),
                                ));
                            }
                        };
                        if !busy {
                            attempted = true;
                            let create_started = tokio::time::Instant::now();
                            // Only the idle wait is bounded. Creation follows the same path and
                            // bounds as the GUI; dropping it could leave a claim or checkout.
                            let create = this.create_work_round_checked(
                                work,
                                a.request.clone(),
                                Some(a.title.clone()),
                                a.from.as_deref(),
                                Some((key.1, lead)),
                            );
                            tokio::pin!(create);
                            let result = tokio::select! {
                                result = &mut create => result,
                                _ = tokio::time::sleep(wait_limit) => {
                                    let observer = this.clone();
                                    let observer = tokio::spawn(async move {
                                        observer.notice(lead, &format!("run_next-start:{work}"), &format!("The next round is still starting in the creation stage; it has not been cancelled. Check work {work} and its checkout, or ask a person to investigate."), crossagents_core::NoticeClass::Decide).await;
                                    });
                                    let result = create.await;
                                    observer.abort();
                                    let _ = observer.await;
                                    result
                                }
                            };
                            match result {
                                Err(CoreError::Busy(_)) => {
                                    attempted = false;
                                    deadline += create_started.elapsed();
                                }
                                result => break result.map(|_| ()),
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                } else {
                    Err(CoreError::Busy(
                        "timed out waiting for the lead's turn to end".into(),
                    ))
                };
                if let Err(err) = result {
                    let state = if !attempted
                        || err
                            .to_string()
                            .contains("source round or work lead changed")
                        || err.to_string().contains("lead's access changed")
                    {
                        "The scheduled request was cancelled before a round was created."
                    } else {
                        "The scheduled request is no longer running because creation failed; check whether a round was created before retrying."
                    };
                    this.notice(
                        lead,
                        &format!("run_next:{work}"),
                        &format!("Scheduled next round: {state} Reason: {err}. Check work {work}; if no round exists, resolve the cause and wait for the lead to be idle before calling run_next again. Inspect and resolve any checkout conflict first."),
                        crossagents_core::NoticeClass::Decide,
                    )
                    .await;
                }
            });
            return Ok(scheduled);
        }
        let next = self
            .create_work_round_checked(
                work,
                a.request,
                Some(a.title),
                a.from.as_deref(),
                Some((run.id, caller.id)),
            )
            .await?;
        Ok(json!({ "run_id": next.id, "work_id": work, "status": next.status }))
    }

    /// Records a work group. Every run is in one: a group of its own when it starts, the
    /// same group as the rounds that follow it.
    pub async fn create_work_group(
        &self,
        title: &str,
        repo: std::path::PathBuf,
        lead: AgentId,
    ) -> Result<Work, CoreError> {
        let now = Utc::now();
        let work = Work {
            id: WorkId::new(),
            title: title.to_owned(),
            repo,
            lead,
            team: Vec::new(),
            created_at: now,
            updated_at: now,
            archived_at: None,
        };
        self.store().insert_work(&work).await?;
        self.publish(EventKind::WorkCreated { work: work.clone() })
            .await;
        Ok(work)
    }

    /// The group `run` is in, made for it when it has none (a run whose lead carries on
    /// from it): the round that follows then reuses
    /// its checkout and branch instead of starting over from the base branch.
    /// `run` is left as the stored one, so recording the group never writes the fields a
    /// caller read earlier over what the run has become since (its status, its lead).
    pub async fn work_of_run(&self, run: &mut Run) -> Result<Work, CoreError> {
        let _guard = self.lock(run.id).await;
        let mut latest = self.store().get_run(run.id).await?;
        let work = match latest.work_id {
            Some(id) => self.store().get_work(id).await?,
            None => {
                let work = self
                    .create_work_group(&latest.title, latest.repo.clone(), latest.planner)
                    .await?;
                let mut work = work;
                if !latest.config.team.is_empty() {
                    work.team = latest.config.team.clone();
                    self.store().update_work(&work).await?;
                    self.publish(EventKind::WorkUpdated { work: work.clone() })
                        .await;
                }
                latest.work_id = Some(work.id);
                latest.updated_at = Utc::now();
                self.store().update_run(&latest).await?;
                work
            }
        };
        *run = latest;
        Ok(work)
    }

    /// Shared by the conversation tool and the work group's next-round API.
    pub async fn create_work_round(
        &self,
        id: crossagents_core::WorkId,
        request: String,
        title: Option<String>,
        from: Option<&str>,
    ) -> Result<Run, CoreError> {
        self.create_work_round_checked(id, request, title, from, None)
            .await
    }

    async fn create_work_round_checked(
        &self,
        id: WorkId,
        request: String,
        title: Option<String>,
        from: Option<&str>,
        source: Option<(crossagents_core::RunId, AgentId)>,
    ) -> Result<Run, CoreError> {
        if from.is_some_and(|from| from != "base") {
            return Err(CoreError::Conflict("from only accepts base".into()));
        }
        let work = self.store().get_work(id).await?;
        let previous = self
            .store()
            .list_runs()
            .await?
            .into_iter()
            .find(|r| r.work_id == Some(id));
        let mut config = previous
            .as_ref()
            .map(|r| r.config.clone())
            .unwrap_or(RunConfig {
                worker: work.lead,
                reviewer: None,
                auto_approve: false,
                max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
                team: Vec::new(),
                policy: RunPolicy::default(),
            });
        // The group's team, which a conversation's recruits may have joined since.
        if !work.team.is_empty() {
            config.team = work.team.clone();
        }
        self.create_run_for_work_from_checked(
            NewRun {
                origin_chat_id: None,
                request,
                title,
                planner: work.lead,
                config,
                repo: Some(work.repo),
                base_branch: None,
                // A group whose lead works in place keeps doing so.
                lead_place: previous
                    .as_ref()
                    .map(|r| r.mode().lead)
                    .unwrap_or(crossagents_core::LeadPlace::Worktree),
                attachments: Vec::new(),
            },
            None,
            false,
            Some(id),
            from == Some("base"),
            source,
        )
        .await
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
            .get_agent(&crossagents_core::AgentKey::Id(proposer))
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
        let lead = match self.store().get_agent(&AgentKey::Id(run.planner)).await {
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use crossagents_core::{
        Agent, AgentId, AgentStatus, CoreError, Envelope, EventBus, LandMode, MessageId,
        MessageSource, Role, Run, RunConfig, RunId, RunPolicy, RunStatus, Store, Task, TaskId,
        TaskReport, TaskSpec, TaskStatus, Work, WorkId,
    };
    use crossagents_store_sqlite::SqliteStore;
    use serde_json::{Value, json};
    use tokio::sync::Notify;

    use crate::engine::{Orchestrator, OrchestratorConfig};
    use crate::host::AgentHost;
    use crate::verify::Verifier;
    use crate::workspace::{Synced, WorkspaceProvider};

    #[derive(Default)]
    struct TeamTestHost;

    #[async_trait]
    impl AgentHost for TeamTestHost {
        async fn send(&self, _: AgentId, _: MessageSource, _: String) -> Result<(), CoreError> {
            Ok(())
        }
        async fn send_envelope(
            &self,
            _: AgentId,
            _: Envelope,
            _: bool,
        ) -> Result<(), CoreError> {
            Ok(())
        }
        async fn interrupt(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn withdraw(&self, _: AgentId, _: MessageId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn notify(
            &self,
            _: AgentId,
            _: &str,
            _: &str,
            _: crossagents_core::NoticeClass,
        ) -> Result<(), CoreError> {
            Ok(())
        }
        async fn spawn_agent(&self, _: Agent) -> Result<Agent, CoreError> {
            Err(CoreError::Unsupported("spawn".into()))
        }
        async fn available_models(&self, _: &str) -> Result<Vec<String>, CoreError> {
            Ok(Vec::new())
        }
        fn denied_name_words(&self) -> Vec<String> {
            Vec::new()
        }
        async fn set_model(&self, _: AgentId, _: Option<String>) -> Result<Agent, CoreError> {
            Err(CoreError::Unsupported("model".into()))
        }
        async fn usage_report(&self, _: Option<RunId>) -> Result<Value, CoreError> {
            Ok(json!({}))
        }
        async fn archive_agent(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn stop_agent(&self, _: AgentId) -> Result<(), CoreError> {
            Ok(())
        }
        async fn place(&self, _: AgentId, _: &Path, _: bool) -> Result<(), CoreError> {
            Ok(())
        }
        async fn send_home(&self, _: AgentId) -> Result<bool, CoreError> {
            Ok(true)
        }
        async fn is_busy(&self, _: AgentId) -> bool {
            false
        }
        async fn can_move(&self, _: &Agent) -> bool {
            true
        }
    }

    #[derive(Default)]
    struct BlockingWorkspaces {
        block_create: std::sync::atomic::AtomicBool,
        create_started: Notify,
        create_release: Notify,
    }

    #[async_trait]
    impl WorkspaceProvider for BlockingWorkspaces {
        async fn versioned(&self, _: &Path) -> bool {
            true
        }
        async fn current_branch(&self, _: &Path) -> Result<String, CoreError> {
            Ok("main".into())
        }
        async fn create(&self, _: &Path, _: &str, _: &str, _: &Path) -> Result<(), CoreError> {
            if self.block_create.load(std::sync::atomic::Ordering::SeqCst) {
                self.create_started.notify_one();
                self.create_release.notified().await;
            }
            Ok(())
        }
        async fn commit_all(&self, _: &Path, _: &str) -> Result<bool, CoreError> {
            Ok(false)
        }
        async fn diff_stat(&self, _: &Path, _: &str) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn diff(&self, _: &Path, _: &str, _: &[String]) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn branch_diff(&self, _: &Path, _: &str, _: &str) -> Result<String, CoreError> {
            Ok(String::new())
        }
        async fn merge(&self, _: &Path, _: &str, _: &str) -> Result<(), CoreError> {
            Ok(())
        }
        async fn land(
            &self,
            repo: &Path,
            _: &str,
            _: &str,
            _: LandMode,
            _: &str,
        ) -> Result<String, CoreError> {
            Ok(repo.display().to_string())
        }
        async fn checkout(&self, _: &Path, _: &str, _: &Path) -> Result<(), CoreError> {
            Ok(())
        }
        async fn sync_base(&self, _: &Path, _: &str) -> Result<Synced, CoreError> {
            Ok(Synced::UpToDate)
        }
        async fn remove(&self, _: &Path, _: &Path, _: Option<&str>) -> Result<(), CoreError> {
            Ok(())
        }
        async fn delete_branch(&self, _: &Path, _: &str) -> Result<(), CoreError> {
            Ok(())
        }
        async fn uncommitted(&self, _: &Path) -> Result<Vec<String>, CoreError> {
            Ok(Vec::new())
        }
        async fn head(&self, _: &Path) -> Result<String, CoreError> {
            Ok(String::new())
        }
    }

    struct NoChecks;

    #[async_trait]
    impl Verifier for NoChecks {
        async fn check(&self, _: &Path, _: &[String]) -> Vec<crossagents_core::CheckResult> {
            Vec::new()
        }
    }

    fn make_agent(name: &str, role: Role, home: &Path) -> Agent {
        Agent {
            node: None,
            id: AgentId::new(),
            name: name.into(),
            name_source: Default::default(),
            plugin: "mock".into(),
            driver: None,
            model: None,
            role,
            home: home.to_path_buf(),
            cwd: home.to_path_buf(),
            config: json!({}),
            status: AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            profile: Default::default(),
            topic: None,
            archived_at: None,
        }
    }

    async fn setup_team_fixture(
        block_create: bool,
    ) -> (
        tempfile::TempDir,
        Arc<dyn Store>,
        Arc<BlockingWorkspaces>,
        Arc<Orchestrator>,
        Work,
        Run,
        Task,
        Agent,
        Agent,
    ) {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let ws = Arc::new(BlockingWorkspaces::default());
        ws.block_create
            .store(block_create, std::sync::atomic::Ordering::SeqCst);
        let orchestrator = Orchestrator::new(
            store.clone(),
            Arc::new(EventBus::new(store.clone())),
            Arc::new(TeamTestHost),
            ws.clone(),
            Arc::new(NoChecks),
            OrchestratorConfig {
                worktrees: home.path().join("worktrees"),
                locks: home.path().join("locks"),
                shims: None,
                tool_dirs: Vec::new(),
                build_cache_limit: u64::MAX,
            },
        );
        let lead = make_agent("Ada", Role::Planner, &repo);
        let ann = make_agent("Ann", Role::Worker, &repo);
        let bob = make_agent("Bob", Role::Worker, &repo);
        for a in [&lead, &ann, &bob] {
            store.insert_agent(a).await.unwrap();
        }
        let now = Utc::now();
        let work = Work {
            id: WorkId::new(),
            title: "team work".into(),
            repo: repo.clone(),
            lead: lead.id,
            team: vec![ann.id],
            created_at: now,
            updated_at: now,
            archived_at: None,
        };
        store.insert_work(&work).await.unwrap();
        let run = Run {
            origin_chat_id: None,
            work_id: Some(work.id),
            continuation: None,
            id: RunId::new(),
            title: "r".into(),
            request: "do it".into(),
            planner: lead.id,
            status: RunStatus::Running,
            config: RunConfig {
                worker: ann.id,
                reviewer: None,
                auto_approve: true,
                max_attempts: 2,
                team: vec![ann.id],
                policy: RunPolicy::default(),
            },
            repo,
            base_branch: "main".into(),
            branch: "crossagents/team".into(),
            in_place: false,
            mode: crossagents_core::RunMode::worktree(),
            note: None,
            plan: Vec::new(),
            lead_note: None,
            landed: None,
            summary: None,
            checks: Vec::new(),
            checks_state: None,
            checks_snapshot: None,
            checks_commit: None,
            nothing_to_land: false,
            created_at: now,
            updated_at: now,
        };
        store.insert_run(&run).await.unwrap();
        let task = Task {
            id: TaskId::new(),
            run_id: run.id,
            key: "a".into(),
            title: "task a".into(),
            spec: TaskSpec {
                goal: "do a".into(),
                ..TaskSpec::default()
            },
            depends_on: Vec::new(),
            issuer: Some(lead.id),
            assignee: None,
            reviewer: None,
            worker_template: Some(bob.id),
            reviewer_template: None,
            worker_fresh: false,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status: TaskStatus::Pending,
            attempts: 0,
            runs: Vec::new(),
            nudges: 0,
            branch: None,
            worktree: None,
            report: TaskReport::default(),
            parent: None,
            progress: None,
            handoffs: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        store.insert_task(&task).await.unwrap();
        (home, store, ws, orchestrator, work, run, task, ann, bob)
    }

    #[tokio::test]
    async fn set_work_team_returns_immediately_while_schedule_runs_in_background() {
        let (_home, store, ws, orchestrator, work, run, task, ann, bob) =
            setup_team_fixture(true).await;

        let started = std::time::Instant::now();
        let updated = orchestrator
            .set_work_team(work.id, vec![ann.id, bob.id], Some(bob.id))
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(updated.team, vec![ann.id, bob.id]);
        let stored_run = store.get_run(run.id).await.unwrap();
        assert_eq!(stored_run.config.team, vec![ann.id, bob.id]);
        assert_eq!(stored_run.config.worker, bob.id);

        // Background schedule reaches BlockingWorkspaces::create and finishes after release.
        tokio::time::timeout(Duration::from_secs(2), ws.create_started.notified())
            .await
            .expect("background schedule should start");
        ws.create_release.notify_one();

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let current = store.get_task(task.id).await.unwrap();
                if current.status == TaskStatus::Running {
                    assert_eq!(current.assignee, Some(bob.id));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("task should dispatch after schedule unblocks");
    }

    #[tokio::test]
    async fn set_work_team_returns_immediately_even_when_run_lock_is_held() {
        let (_home, store, _ws, orchestrator, work, run, task, ann, bob) =
            setup_team_fixture(false).await;

        let guard = orchestrator.lock_run(run.id).await;
        let started = std::time::Instant::now();
        let updated = orchestrator
            .set_work_team(work.id, vec![ann.id, bob.id], Some(bob.id))
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(updated.team, vec![ann.id, bob.id]);
        assert_eq!(store.get_work(work.id).await.unwrap().team, vec![ann.id, bob.id]);

        drop(guard);

        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let stored_run = store.get_run(run.id).await.unwrap();
                let current = store.get_task(task.id).await.unwrap();
                if stored_run.config.team == vec![ann.id, bob.id]
                    && current.status == TaskStatus::Running
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background task should sync run config and dispatch once lock is released");
    }
}
