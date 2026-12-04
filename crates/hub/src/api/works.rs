use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::Utc;
use crossagents_api_types::{
    ArchiveWorkRequest, ListHistoryResponse, ListWorksResponse, RenameWorkRequest,
    UpdateWorkPermissionRequest, UpdateWorkTeamRequest, WorkDetail, WorkRound,
};
use crossagents_core::{AgentId, CoreError, EventKind, RunId};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState};

/// A run by full id, or by a unique prefix or suffix of it (the suffix appears in branch
/// names).
pub(crate) async fn resolve_run(state: &AppState, key: &str) -> ApiResult<RunId> {
    if let Ok(id) = key.parse::<RunId>() {
        return Ok(id);
    }
    let key = key.trim().to_lowercase().replace('-', "");
    if key.len() < 4 {
        return Err(AppError::bad_request(
            "give at least 4 characters of the run id",
        ));
    }
    let matches: Vec<RunId> = state
        .store()
        .list_runs()
        .await?
        .into_iter()
        .map(|r| r.id)
        .filter(|id| {
            let hex = id.to_string().replace('-', "");
            hex.starts_with(&key) || hex.ends_with(&key)
        })
        .collect();
    match matches.as_slice() {
        [id] => Ok(*id),
        [] => Err(CoreError::NotFound {
            kind: "run",
            id: key,
        }
        .into()),
        _ => Err(AppError::bad_request(format!(
            "{key:?} matches several runs"
        ))),
    }
}

pub(super) async fn agent_id(state: &AppState, key: &str) -> ApiResult<AgentId> {
    Ok(super::agent_by_key(state, key).await?.id)
}

/// `POST /v1/works/{id}/title`: renames a work group. A blank title is refused, as
/// `create_work` refuses one; the stored group keeps its runs and lead.
pub(super) async fn rename_work(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<RenameWorkRequest>,
) -> ApiResult<Json<crossagents_core::Work>> {
    let id = id
        .parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let title = req.title.trim();
    if title.is_empty() {
        return Err(CoreError::Conflict("the work title is empty".into()).into());
    }
    Ok(Json(state.orchestrator.rename_work(id, title.to_owned()).await?))
}

/// `POST /v1/works/{id}/archive`: archives a work group (or restores it), cascading to
/// its lead and recruited teammates.
pub(super) async fn archive_work(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ArchiveWorkRequest>,
) -> ApiResult<Json<crossagents_core::Work>> {
    let id = id
        .parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let at = req.archived.then(Utc::now);
    let work = state.orchestrator.set_work_archived(id, at).await?;
    if state.store().team_work(work.lead).await.ok().flatten() == Some(work.id) {
        match state.runtime.archive(work.lead, req.archived).await {
            Ok(lead) => {
                let checkout = if req.archived {
                    state.orchestrator.lead_left(&lead).await
                } else {
                    state.orchestrator.lead_returned(&lead).await
                };
                if let Err(err) = checkout {
                    tracing::warn!(agent = %lead.name, error = %err, "cannot update the run checkout");
                }
            }
            Err(CoreError::NotFound { .. }) => {}
            Err(err) => return Err(err.into()),
        }
    }
    let _ = state
        .bus
        .publish(EventKind::WorkUpdated { work: work.clone() })
        .await;
    Ok(Json(work))
}

/// The person can start a round in an existing work group, including a group whose
/// prior rounds were deleted or whose first round did not start.
pub(super) async fn start_round(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crossagents_api_types::StartWorkRoundRequest>,
) -> ApiResult<(axum::http::StatusCode, Json<crossagents_core::Run>)> {
    let id = id.parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let work = state.store().get_work(id).await?;
    let lead = state.store().get_agent(work.lead).await?;
    let attachments = super::transcript::store_uploads(&state, &lead, req.attachments).await?;
    let mut run = state.orchestrator.start_work_round(id, req.request, req.title, attachments).await?;
    run.delivery = Some(state.orchestrator.project_delivery(&run).await);
    Ok((axum::http::StatusCode::CREATED, Json(run)))
}

pub(super) async fn list_works(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<ListWorksResponse>> {
    Ok(Json(ListWorksResponse {
        works: state.store().list_works().await?,
    }))
}

pub(super) async fn get_work(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkDetail>> {
    let id = id
        .parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let work = state.store().get_work(id).await?;
    let all_runs = state.store().list_runs().await?;
    let all_history = state.store().list_run_history(None).await?;
    let places = crossagents_core::round_places(&crossagents_core::seats_of(&all_runs, &all_history));
    let mut runs: Vec<_> = all_runs
        .into_iter()
        .filter(|r| r.work_id == Some(id))
        .collect();
    runs.sort_by_key(|run| places.get(&run.id).map_or(u32::MAX, |place| place.round));
    for run in &mut runs {
        run.delivery = Some(state.orchestrator.project_delivery(run).await);
    }
    // Its rounds that ended, including the ones since deleted: what the group did outlives
    // the runs in it.
    let history: Vec<_> = all_history
        .into_iter()
        .filter(|entry| entry.work_id == Some(id))
        .collect();
    let mut rounds: Vec<WorkRound> = places
        .iter()
        .filter(|(_, place)| place.work_id == id)
        .map(|(run_id, place)| WorkRound {
            run_id: *run_id,
            round: place.round,
            deleted: !runs.iter().any(|run| run.id == *run_id),
            activity: None,
        })
        .collect();
    for round in &mut rounds {
        if let Some(run) = runs.iter().find(|run| run.id == round.run_id).filter(|run| !run.status.is_terminal()) {
            let tasks = state.store().list_tasks(run.id).await?;
            round.activity = state.execution(run, &tasks).await?.activity;
        }
    }
    rounds.sort_by_key(|round| round.round);
    Ok(Json(WorkDetail {
        work,
        runs,
        history,
        rounds,
    }))
}

/// `GET /v1/history?repo=<path>`: what runs left in a workspace, the deleted ones too. Without
/// `repo`, every workspace's.
#[derive(Debug, Deserialize)]
pub(super) struct HistoryQuery {
    #[serde(default)]
    repo: Option<String>,
}

pub(super) async fn list_history(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<ListHistoryResponse>> {
    let repo = q
        .repo
        .map(|repo| repo.trim().to_owned())
        .filter(|repo| !repo.is_empty())
        .map(PathBuf::from);
    Ok(Json(ListHistoryResponse {
        history: state.store().list_run_history(repo.as_deref()).await?,
    }))
}

/// `PUT /v1/works/{id}/team`: changes the group's team (see [`Orchestrator::set_work_team`]);
/// returns the group.
pub(super) async fn update_work_team(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateWorkTeamRequest>,
) -> ApiResult<Json<crossagents_core::Work>> {
    let id = id
        .parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let mut members = Vec::new();
    for key in &req.members {
        members.push(agent_id(&state, key).await?);
    }
    let worker = match &req.worker {
        Some(key) => Some(agent_id(&state, key).await?),
        None => None,
    };
    Ok(Json(
        state.orchestrator.set_work_team(id, members, worker).await?,
    ))
}

/// `PUT /v1/works/{id}/team-permission`: one durable user choice for all workers.
pub(super) async fn update_work_permission(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateWorkPermissionRequest>,
) -> ApiResult<Json<crossagents_core::Work>> {
    let id = id.parse::<crossagents_core::WorkId>()
        .map_err(|_| CoreError::Conflict("invalid work id".into()))?;
    let work = state.orchestrator.set_work_permission(id, req.permission.into()).await?;
    Ok(Json(work))
}
