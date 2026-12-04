use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::Utc;
use crossagents_api_types::{
    ApproveRunRequest, ChangesResponse, CreateRunRequest, DeleteRunResponse, FinishRequest,
    LandRequest, ListRunsResponse, RejectRunRequest, RunDetail, RunTrace, TaskTrace,
    UpdateRunPolicyRequest,
};
use crossagents_core::{CoreError, EventKind, LandMode, Run, RunConfig, RunId, TaskId};
use crossagents_orchestrator::{ApplyInPlaceResult, Approval, DeleteRun, InplaceChanges, NewRun};
use serde::Deserialize;

use super::transcript::store_uploads;
use super::works::agent_id;
use super::{ApiResult, AppError, AppState, EVENT_PAGE, resolve_run};

pub(super) async fn create_run(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateRunRequest>,
) -> ApiResult<(StatusCode, Json<Run>)> {
    let reviewer = match &req.reviewer {
        Some(key) => Some(agent_id(&state, key).await?),
        None => None,
    };
    let mut team = Vec::new();
    for name in req.team.iter().flatten() {
        team.push(agent_id(&state, name).await?);
    }
    let planner = agent_id(&state, &req.planner).await?;
    let worker = match &req.worker {
        Some(key) => agent_id(&state, key).await?,
        None => planner,
    };
    // The planner's workspace, wherever it works now (an ended run's checkout, say), from
    // the branch it is on.
    let planner_agent = state.store().get_agent(planner).await?;
    let (repo, base_branch) = (planner_agent.home().to_path_buf(), None);
    let attachments =
        store_uploads(&state, &planner_agent, req.attachments.unwrap_or_default()).await?;
    let new = NewRun {
        attachments,
        request: req.request,
        title: req.title,
        planner,
        team_permission: req.team_permission,
        repo: Some(repo),
        base_branch,
        lead_place: req
            .lead_place
            .unwrap_or(crossagents_core::LeadPlace::Worktree),
        config: RunConfig {
            worker,
            reviewer,
            auto_approve: req.auto_approve,
            max_attempts: req.max_attempts.unwrap_or(RunConfig::DEFAULT_MAX_ATTEMPTS),
            team,
            policy: req.policy.unwrap_or_default(),
        },
    };
    let mut run = state
        .orchestrator
        .create_run_with_choice(new, req.fresh, req.restore)
        .await?;
    run.delivery = Some(state.orchestrator.project_delivery(&run).await);
    Ok((StatusCode::CREATED, Json(run)))
}

pub(super) async fn list_runs(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<ListRunsResponse>> {
    let mut runs = state.store().list_runs().await?;
    for run in &mut runs {
        run.delivery = Some(state.orchestrator.project_delivery(run).await);
    }
    Ok(Json(ListRunsResponse { runs }))
}

async fn run_detail(state: &AppState, id: RunId) -> ApiResult<Json<RunDetail>> {
    let mut run = state.store().get_run(id).await?;
    run.delivery = Some(state.orchestrator.project_delivery(&run).await);
    let round = state.store().round_index().await?.get(&id).map(|place| place.round);
    let tasks = state.store().list_tasks(id).await?;
    let execution = state.execution(&run, &tasks).await?;
    let mut task_verification = std::collections::BTreeMap::new();
    for task in &tasks {
        if let Some(verification) = state.orchestrator.task_verification(&run, task).await {
            task_verification.insert(task.id, verification);
        }
    }
    Ok(Json(RunDetail {
        task_verification: (!task_verification.is_empty()).then_some(task_verification),
        activity: execution.activity,
        task_activity: Some(execution.tasks),
        round: round.or_else(|| run.work_id.is_none().then_some(1)),
        run,
        tasks,
    }))
}

pub(super) async fn get_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    run_detail(&state, id).await
}

pub(super) async fn approve_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    req: Option<Json<ApproveRunRequest>>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    let req = req.map(|Json(r)| r).unwrap_or_default();
    let mut assignees = Vec::new();
    for (task, worker) in req.assignees.into_iter().flatten() {
        let worker = match worker {
            Some(key) => Some(agent_id(&state, &key).await?),
            None => None,
        };
        assignees.push((task, worker));
    }
    let overrides = req
        .overrides
        .into_iter()
        .flatten()
        .map(|(task, pick)| {
            (
                task,
                crossagents_orchestrator::TaskOverride {
                    model: pick.model,
                    effort: pick.effort,
                },
            )
        })
        .collect();
    let approval = Approval {
        policy: req.policy,
        assignees,
        overrides,
    };
    state.orchestrator.approve(id, approval).await?;
    run_detail(&state, id).await
}

pub(super) async fn reject_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<RejectRunRequest>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    state.orchestrator.reject(id, req.reason).await?;
    run_detail(&state, id).await
}

pub(super) async fn cancel_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    state.orchestrator.cancel(id).await?;
    run_detail(&state, id).await
}

/// What `DELETE /v1/runs/{key}` takes: delete the run's branches too, and delete it even with
/// uncommitted work in its checkout.
#[derive(Debug, Default, Deserialize)]
pub(super) struct DeleteRunQuery {
    #[serde(default)]
    branches: bool,
    #[serde(default)]
    force: bool,
}

/// Deletes a run that ended: its row, its tasks, the agents it started, its working copies
/// and, by choice, its branches. A checkout with unlanded work answers 409 with the files.
pub(super) async fn delete_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(q): Query<DeleteRunQuery>,
) -> ApiResult<Json<DeleteRunResponse>> {
    let id = resolve_run(&state, &key).await?;
    let done = state
        .orchestrator
        .delete_run(
            id,
            DeleteRun {
                branches: q.branches,
                force: q.force,
            },
        )
        .await?;
    Ok(Json(DeleteRunResponse {
        agents: crossagents_api_types::DeletedRunAgents {
            returned: done.agents.returned,
            archived: done.agents.archived,
        },
        worktrees: done.worktrees,
        branches: done.branches,
        warnings: done.warnings,
    }))
}

/// The person lands a run (whatever the run's policy says about the lead).
pub(super) async fn land_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<LandRequest>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    state
        .orchestrator
        .land(id, req.mode.unwrap_or(LandMode::Merge), "person", None)
        .await?;
    run_detail(&state, id).await
}

/// The person changes how a run that is already going continues by itself, and may hand its
/// allowance out again (a run whose wakeups ran out otherwise stays where it is until the
/// person writes to the lead). The clock reads the policy back on every tick, so the write
/// is all it takes; `null` on `continuation` in the run is what the clock checks.
pub(super) async fn update_run_policy(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<UpdateRunPolicyRequest>,
) -> ApiResult<Json<RunDetail>> {
    if req.continuation.is_none()
        && !req.reset_attempts
        && req.plan_approval.is_none()
        && req.land.is_none()
    {
        return Err(AppError::bad_request(
            "say what to change: continuation (on or off, with its limits), plan_approval, land, or reset_attempts",
        ));
    }
    let id = resolve_run(&state, &key).await?;
    // Under the run's lock, as the continuation clock reads and writes the same record: a
    // pass that read the run before this write wrote its copy back after it, and the person's
    // change (a new cap) was silently gone.
    let guard = state.orchestrator.lock_run(id).await;
    let mut run = state.store().get_run(id).await?;
    if let Some(plan_approval) = req.plan_approval {
        // As approving a plan settles it (the GUI's plan card did the same): a run that starts
        // by itself does not leave questions waiting on a person who said not to wait.
        run.config.policy.plan_approval = plan_approval;
        run.config.policy.human_ask = match plan_approval {
            crossagents_core::PlanApproval::Auto => crossagents_core::AskPolicy::Timeout,
            crossagents_core::PlanApproval::Required => crossagents_core::AskPolicy::Allow,
        };
    }
    if let Some(land) = req.land {
        run.config.policy.land = land;
    }
    if let Some(update) = req.continuation {
        if update.enabled {
            // Kept as a value and edited field by field: a limit the request does not
            // mention keeps what the run had (or the default when it had no policy), and a
            // limit added to the policy later does not have to be named here.
            let mut policy = run.config.policy.continuation.take().unwrap_or_default();
            if let Some(max_attempts) = update.max_attempts {
                policy.max_attempts = max_attempts;
            }
            if let Some(interval_seconds) = update.interval_seconds {
                policy.interval_seconds = interval_seconds;
            }
            run.config.policy.continuation = Some(policy);
            if let Some(state) = run.continuation.as_mut()
                && !state.is_waiting_for_user()
                && state.health.is_paused()
            {
                state.phase = "automation_paused".into();
                state.next_step = state.health.pause_reason.clone().unwrap_or_default();
            }
        } else {
            // Turning off wakeups withdraws their reservation, but keeps the wait and
            // breaker history. Only an explicit reset_attempts re-arms a tripped breaker.
            run.config.policy.continuation = None;
            if let Some(state) = run.continuation.as_mut() {
                state.next_at = None;
                state.last_attempt_at = None;
                if !state.is_waiting_for_user() {
                    state.phase = "disabled".into();
                    state.next_step.clear();
                }
            }
        }
    }
    if req.reset_attempts
        && let Some(mut continuation) = run.continuation.take()
    {
        // A fresh allowance: the cap is counted from zero, and the fact that the person
        // was told the old one ran out is forgotten, so the next exhaustion tells again.
        continuation.attempts = 0;
        continuation.exhausted_notified = false;
        // Re-arming also lifts a pause the automation breaker set: the person has looked at
        // the failing stretch and asked for it to run again, so the counts start over.
        continuation.health = Default::default();
        // The clock arms the next wakeup from the interval it reads; it does not fire
        // one immediately.
        continuation.next_at = None;
        continuation.last_attempt_at = None;
        run.continuation = Some(continuation);
    }
    run.updated_at = Utc::now();
    state.orchestrator.commit_continuation(&run).await?;
    if let Some(continuation) = run.continuation.as_deref()
        && let Err(error) = state
            .bus
            .publish(EventKind::RunContinuationChanged {
                id,
                state: continuation.clone(),
            })
            .await
    {
        tracing::error!(%error, run = %id, "cannot publish a policy change");
    }
    drop(guard);
    run_detail(&state, id).await
}

/// What happened in a run, by task, from its events.
pub(super) async fn run_trace(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<RunTrace>> {
    let id = resolve_run(&state, &key).await?;
    let mut tracer = crossagents_api_types::trace::Tracer::new(id);
    let mut after = 0;
    loop {
        let page = state.store().events_since(after, EVENT_PAGE).await?;
        let Some(last) = page.last().map(|e| e.seq) else {
            break;
        };
        after = last;
        for event in &page {
            tracer.push(event);
        }
    }
    let mut trace = tracer.finish();
    // The tasks as stored: titles, the latest status, failures; and tasks with no events.
    for task in state.store().list_tasks(id).await? {
        let found = trace.tasks.iter_mut().find(|t| t.task_id == Some(task.id));
        let entry = match found {
            Some(entry) => entry,
            None => {
                trace.tasks.push(TaskTrace {
                    task_id: Some(task.id),
                    key: task.key.clone(),
                    ..TaskTrace::default()
                });
                let idx = trace.tasks.len() - 1;
                &mut trace.tasks[idx]
            }
        };
        entry.title = Some(task.title.clone());
        entry.status = Some(task.status);
        entry.failure = task.report.failure.clone();
    }
    Ok(Json(trace))
}

/// A task of `run` by id or key (`auth` or `#auth`).
pub(super) async fn resolve_task(state: &AppState, run: RunId, key: &str) -> ApiResult<TaskId> {
    if let Ok(id) = key.parse::<TaskId>() {
        return Ok(id);
    }
    let key = key.trim().trim_start_matches('#');
    state
        .store()
        .list_tasks(run)
        .await?
        .into_iter()
        .find(|t| t.key == key)
        .map(|t| t.id)
        .ok_or_else(|| {
            CoreError::NotFound {
                kind: "task",
                id: key.to_owned(),
            }
            .into()
        })
}

pub(super) fn changes_response(
    changes: crossagents_orchestrator::Changes,
) -> Json<ChangesResponse> {
    Json(ChangesResponse {
        base: changes.base,
        head: changes.head,
        diff: changes.diff,
        truncated: changes.truncated,
    })
}

/// What landing the run would bring into its base branch.
pub(super) async fn run_diff(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<ChangesResponse>> {
    let run = resolve_run(&state, &key).await?;
    Ok(changes_response(state.orchestrator.run_changes(run).await?))
}

/// The person closes a run; open tasks are cancelled.
pub(super) async fn finish_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<FinishRequest>,
) -> ApiResult<Json<RunDetail>> {
    let id = resolve_run(&state, &key).await?;
    state.orchestrator.finish(id, req.summary, true).await?;
    run_detail(&state, id).await
}

/// `POST /v1/runs/{key}/apply` — write the workers' results into the person's own directory:
/// three-way, once, and never a commit there. Safe to call again: a result already applied
/// writes nothing.
pub(super) async fn apply_run(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<ApplyInPlaceResult>> {
    let id = resolve_run(&state, &key).await?;
    Ok(Json(state.orchestrator.apply_in_place(id).await?))
}

/// `GET /v1/runs/{key}/integration` — what the workers did, which the person's own directory
/// does not hold until an apply: the diff against the dispatch snapshot, and the integration
/// commit already applied, if any.
pub(super) async fn run_integration(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<InplaceChanges>> {
    let id = resolve_run(&state, &key).await?;
    Ok(Json(state.orchestrator.inplace_changes(id).await?))
}
