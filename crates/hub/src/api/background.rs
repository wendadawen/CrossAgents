use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use crossagents_api_types::{
    BackgroundReminder, BackgroundResponse, BackgroundWatch, ListNotesResponse,
    SearchSessionsResponse, VerifyingTask,
};
use crossagents_core::{AgentId, Run, RunId, Task, TaskId};
use serde::Deserialize;

use super::{ApiResult, AppState, resolve_run};

#[derive(Debug, Deserialize)]
pub(super) struct NotesQuery {
    #[serde(default)]
    scope: crossagents_core::NoteScope,
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    work: Option<crossagents_core::WorkId>,
}

pub(super) async fn list_notes(
    State(state): State<Arc<AppState>>,
    Query(query): Query<NotesQuery>,
) -> ApiResult<Json<ListNotesResponse>> {
    let run_id = match (&query.scope, &query.run) {
        (crossagents_core::NoteScope::Run, Some(key)) => Some(resolve_run(&state, key).await?),
        _ => None,
    };
    Ok(Json(ListNotesResponse {
        notes: state.store().list_notes(query.scope, run_id, query.work, "").await?,
    }))
}

#[derive(Deserialize)]
pub(super) struct SearchSessionsQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /v1/search/sessions`: full-text search across past conversations (inputs, replies, topics).
pub(super) async fn search_sessions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchSessionsQuery>,
) -> ApiResult<Json<SearchSessionsResponse>> {
    let q = query.q.trim().to_owned();
    if q.is_empty() {
        return Ok(Json(SearchSessionsResponse {
            query: q,
            hits: Vec::new(),
        }));
    }
    let agent = match query
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(key) => Some(super::agent_by_key(&state, key).await?.id),
        None => None,
    };
    let hits = state
        .store()
        .search_sessions(&crossagents_core::SessionSearchQuery {
            query: q.clone(),
            agent,
            cwd: query
                .cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            include_archived: query.archived,
            limit: query.limit.unwrap_or(20).clamp(1, 50),
        })
        .await?;
    Ok(Json(SearchSessionsResponse { query: q, hits }))
}

/// The background board: every agent's reminders and watches, and the tasks being verified.
pub(super) async fn background(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<BackgroundResponse>> {
    use std::collections::HashMap;
    let store = state.store();
    let names: HashMap<AgentId, String> = store
        .list_agents()
        .await?
        .into_iter()
        .map(|a| (a.id, a.name))
        .collect();
    let name_of = |id: &AgentId| names.get(id).cloned().unwrap_or_else(|| id.to_string());

    let mut tasks: HashMap<TaskId, Task> = HashMap::new();
    let mut runs: HashMap<RunId, Run> = HashMap::new();
    // The run each agent works in: as a lead, a worker or a reviewer (the newest run wins).
    let mut agent_run: HashMap<AgentId, (DateTime<Utc>, RunId)> = HashMap::new();
    let mut note_agent = |agent: AgentId, at: DateTime<Utc>, run: RunId| {
        let slot = agent_run.entry(agent).or_insert((at, run));
        if at >= slot.0 {
            *slot = (at, run);
        }
    };
    for run in store.list_runs().await? {
        note_agent(run.planner, run.created_at, run.id);
        for task in store.list_tasks(run.id).await? {
            for agent in [task.assignee, task.reviewer].into_iter().flatten() {
                note_agent(agent, run.created_at, run.id);
            }
            tasks.insert(task.id, task);
        }
        runs.insert(run.id, run);
    }
    let run_of_agent = |id: &AgentId| agent_run.get(id).map(|(_, run)| *run);

    let reminders = store
        .list_reminders(None)
        .await?
        .into_iter()
        .map(|reminder| {
            let task = reminder.task.and_then(|id| tasks.get(&id));
            BackgroundReminder {
                owner_name: name_of(&reminder.owner),
                task_key: task.map(|t| t.key.clone()),
                run_id: task
                    .map(|t| t.run_id)
                    .or_else(|| run_of_agent(&reminder.owner)),
                reminder,
            }
        })
        .collect();

    let mut watches: Vec<BackgroundWatch> = store
        .list_watches(None)
        .await?
        .into_iter()
        .map(|watch| {
            let (target_name, run_id) = match &watch.target {
                crossagents_core::WatchTarget::Task { task_id } => match tasks.get(task_id) {
                    Some(t) => (format!("#{}", t.key), Some(t.run_id)),
                    None => (task_id.to_string(), None),
                },
                crossagents_core::WatchTarget::Agent { agent_id } => (name_of(agent_id), None),
            };
            BackgroundWatch {
                owner_name: name_of(&watch.owner),
                target_name,
                run_id: run_id.or_else(|| run_of_agent(&watch.owner)),
                watch,
            }
        })
        .collect();
    watches.sort_by_key(|a| std::cmp::Reverse(a.watch.created_at));

    let mut verifying: Vec<VerifyingTask> = tasks
        .values()
        .filter(|t| t.status == crossagents_core::TaskStatus::Verifying)
        .map(|t| VerifyingTask {
            task_id: t.id,
            run_id: t.run_id,
            run_title: runs
                .get(&t.run_id)
                .map(|r| r.title.clone())
                .unwrap_or_default(),
            key: t.key.clone(),
            title: t.title.clone(),
            assignee: t.assignee,
            assignee_name: t.assignee.as_ref().map(name_of),
            checks: t.spec.acceptance.len() as u32,
            since: t.updated_at,
        })
        .collect();
    verifying.sort_by_key(|a| a.since);

    Ok(Json(BackgroundResponse {
        reminders,
        watches,
        verifying,
    }))
}

/// Cancels an agent's reminder from the board, as `remind_cancel` does for its owner.
pub(super) async fn cancel_reminder(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    // The same deletion `remind_cancel` makes, for any owner; an unknown id is a 404.
    state.store().delete_reminder(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
