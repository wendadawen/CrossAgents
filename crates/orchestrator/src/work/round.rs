#[cfg(test)]
use chrono::Utc;
#[cfg(test)]
use crossagents_core::Work;
use crossagents_core::{
    Agent, AgentId, CoreError, EventKind, Run, RunConfig, RunPolicy, WorkId,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::{NewRun, Orchestrator};

/// Owns a scheduled registration until its background task is dropped, including on
/// panic or cancellation before the task is first polled.
struct ScheduledRoundGuard {
    orchestrator: std::sync::Arc<Orchestrator>,
    key: (WorkId, crossagents_core::RunId),
}

impl Drop for ScheduledRoundGuard {
    fn drop(&mut self) {
        crate::engine::lock_unpoisoned(&self.orchestrator.scheduled_rounds).remove(&self.key);
    }
}

impl Orchestrator {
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
        let run = self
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
        let work = run.work_id.ok_or_else(|| CoreError::Conflict("round has no work group".into()))?;
        if self.store.team_work(caller.id).await? != Some(work) {
            return Err(CoreError::Conflict("session does not own this work group".into()));
        }
        let checkout = self.integration_path(&run);
        if run.works_in_checkout()
            && (caller.cwd != checkout || !checkout.exists())
            && self.host.can_move(caller).await
        {
            let key = (work, run.id);
            let scheduled = json!({ "work_id": work, "source_run_id": run.id, "status": "scheduled", "message": "The next round will start after this turn ends and the lead is idle. This schedule is not persistent: if the hub restarts, call run_next again after it restarts." });
            if !crate::engine::lock_unpoisoned(&self.scheduled_rounds).insert(key) {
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
                                Vec::new(),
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
                Vec::new(),
            )
            .await?;
        Ok(json!({ "run_id": next.id, "work_id": work, "status": next.status }))
    }

    /// Records a work group. Every run is in one: a group of its own when it starts, the
    /// same group as the rounds that follow it.
    #[cfg(test)]
    pub(crate) async fn create_work_group(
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
            team_permission: None,
            created_at: now,
            updated_at: now,
            archived_at: None,
        };
        self.store().insert_work(&work).await?;
        self.publish(EventKind::WorkCreated { work: work.clone() })
            .await;
        Ok(work)
    }

    /// Starts a round from the work group's explicit human entry point.
    pub async fn start_work_round(
        &self,
        id: WorkId,
        request: String,
        title: Option<String>,
        attachments: Vec<crossagents_core::Attachment>,
    ) -> Result<Run, CoreError> {
        self.create_work_round_checked(id, request, title, None, None, attachments).await
    }

    async fn create_work_round_checked(
        &self,
        id: WorkId,
        request: String,
        title: Option<String>,
        from: Option<&str>,
        source: Option<(crossagents_core::RunId, AgentId)>,
        attachments: Vec<crossagents_core::Attachment>,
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
                request,
                title,
                team_permission: None,
                planner: work.lead,
                config,
                repo: Some(work.repo),
                base_branch: None,
                // A group whose lead works in place keeps doing so.
                lead_place: previous
                    .as_ref()
                    .map(|r| r.mode().lead)
                    .unwrap_or(crossagents_core::LeadPlace::Worktree),
                attachments,
            },
            None,
            false,
            Some(id),
            from == Some("base"),
            source,
        )
        .await
    }
}
