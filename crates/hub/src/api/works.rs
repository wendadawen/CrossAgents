use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::Utc;
use crossagents_api_types::{
    ArchiveWorkRequest, ListHistoryResponse, ListWorksResponse, RenameWorkRequest,
    UpdateWorkTeamRequest, WorkDetail,
};
use crossagents_core::{AgentId, AgentKey, CoreError, EventKind, RunId};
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
    Ok(state.store().get_agent(&AgentKey::parse(key)).await?.id)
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
    let mut work = state.store().get_work(id).await?;
    work.title = title.to_owned();
    work.updated_at = Utc::now();
    state.store().update_work(&work).await?;
    let _ = state
        .bus
        .publish(EventKind::WorkUpdated { work: work.clone() })
        .await;
    Ok(Json(work))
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
    let work = state.store().archive_work(id, at).await?;
    match state
        .runtime
        .archive(&AgentKey::Id(work.lead), req.archived)
        .await
    {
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
    let _ = state
        .bus
        .publish(EventKind::WorkUpdated { work: work.clone() })
        .await;
    Ok(Json(work))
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
    let runs = state
        .store()
        .list_runs()
        .await?
        .into_iter()
        .filter(|r| r.work_id == Some(id))
        .collect();
    // Its rounds that ended, including the ones since deleted: what the group did outlives
    // the runs in it.
    let history = state
        .store()
        .list_run_history(None)
        .await?
        .into_iter()
        .filter(|entry| entry.work_id == Some(id))
        .collect();
    Ok(Json(WorkDetail {
        work,
        runs,
        history,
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
