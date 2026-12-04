use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::Utc;
use crossagents_api_types::{
    AgentCommandsResponse, AgentExecution, AgentExecutionResponse, AgentSettingsRequest,
    ArchiveAgentRequest, ErrorCode, RenameAgentRequest, SetModelRequest, SetTopicRequest,
};
use crossagents_core::{Agent, AgentStatus, EventKind, Task};

use super::super::{ApiResult, AppError, AppState};
use super::{CURSOR_WINDOWS_GUARD_ERROR, apply_proxy_config, resolve_agent_id};

/// `POST /v1/agents/{key}/settings`: which of Claude Code's settings the agent loads, and
/// whether their hooks may run. Persists immediately and stops an idle session asynchronously
/// when a restart is required so the HTTP response never blocks on runtime shutdown.
pub(in crate::api) async fn agent_settings(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<AgentSettingsRequest>,
) -> ApiResult<Json<Agent>> {
    let mut agent = super::super::agent_by_key(&state, &key).await?;
    if req.permission.is_some()
        && let Some(work_id) = state.store().team_work(agent.id).await?
    {
        let work = state.store().get_work(work_id).await?;
        if work.lead != agent.id && (work.team.contains(&agent.id) || state.store()
            .claim_of(agent.id).await?.is_some_and(|claim| claim.role != crossagents_core::ClaimRole::Lead)) {
            return Err(crossagents_core::CoreError::Conflict(
                "worker permission follows its work group".into(),
            ).into());
        }
    }
    if !agent.config.is_object() {
        agent.config = serde_json::json!({});
    }
    let before = agent.config.get("setting_sources").cloned();
    let hooks_before = agent.config.get("allow_hooks").cloned();
    let permission_before = agent.config.get("permission").cloned();
    let proxy_before = agent.config.get("proxy").cloned();
    let Some(config) = agent.config.as_object_mut() else {
        return Err(
            crossagents_core::CoreError::Storage("agent config is not a JSON object".into())
                .into(),
        );
    };
    if let Some(proxy) = req.proxy {
        apply_proxy_config(config, proxy.as_deref())?;
    }
    if let Some(permission) = req.permission {
        if cfg!(windows)
            && agent.plugin == "cursor"
            && permission == Some(crossagents_core::PermissionPolicy::Guard)
        {
            return Err(AppError::bad_request(CURSOR_WINDOWS_GUARD_ERROR));
        }
        match permission {
            Some(p) => {
                let value = serde_json::to_value(p).map_err(|e| {
                    crossagents_core::CoreError::Storage(format!(
                        "cannot serialize permission: {e}"
                    ))
                })?;
                config.insert("permission".into(), value);
            }
            None => {
                config.remove("permission");
            }
        }
    }
    // Off is the default, so it is stored as absence: one shape for "never chose".
    if let Some(allow) = req.allow_hooks {
        if allow {
            config.insert("allow_hooks".into(), true.into());
        } else {
            config.remove("allow_hooks");
        }
    }
    match req.setting_sources {
        None => {
            config.remove("setting_sources");
        }
        Some(sources) => {
            let sources: Vec<&str> = sources
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(bad) = sources
                .iter()
                .find(|s| !["user", "project", "local"].contains(s))
            {
                return Err(AppError::bad_request(format!(
                    "unknown setting source {bad:?} (user, project, local)"
                )));
            }
            config.insert("setting_sources".into(), sources.join(",").into());
        }
    }
    state
        .store()
        .update_agent_config(agent.id, &agent.config)
        .await?;
    let agent = state.store().get_agent(agent.id).await?;
    let needs_restart = (agent.config.get("setting_sources").cloned() != before
        || agent.config.get("allow_hooks").cloned() != hooks_before
        || agent.config.get("permission").cloned() != permission_before
        || agent.config.get("proxy").cloned() != proxy_before)
        && agent.status == AgentStatus::Idle;
    state
        .bus
        .publish(EventKind::AgentUpdated {
            agent: agent.clone(),
        })
        .await?;
    if needs_restart {
        let runtime = state.runtime.clone();
        let agent_id = agent.id;
        tokio::spawn(async move {
            if let Err(err) = runtime.stop(agent_id).await {
                tracing::warn!(%agent_id, error = %err, "failed to stop idle agent after settings change");
            }
        });
    }
    Ok(Json(agent))
}

pub(in crate::api) async fn start_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Agent>> {
    let id = resolve_agent_id(&state, &key).await?;
    state.runtime.check_session_entry(id).await?;
    let agent = state.runtime.start(id).await?;
    Ok(Json(
        state.store().get_agent(agent.id).await?,
    ))
}

pub(in crate::api) async fn rename_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<RenameAgentRequest>,
) -> ApiResult<Json<Agent>> {
    let id = resolve_agent_id(&state, &key).await?;
    Ok(Json(state.runtime.rename(id, &req.name).await?))
}

pub(in crate::api) async fn set_topic(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SetTopicRequest>,
) -> ApiResult<Json<Agent>> {
    let id = resolve_agent_id(&state, &key).await?;
    Ok(Json(state.runtime.set_topic(id, req.topic).await?))
}

/// Moves a session to another working directory (rehoming a chat into a project).
pub(in crate::api) async fn set_agent_cwd(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<crossagents_api_types::SetCwdRequest>,
) -> ApiResult<Json<Agent>> {
    let raw = req.cwd.trim();
    if raw.is_empty() {
        return Err(AppError::bad_request("cwd must not be empty"));
    }
    let existing = super::super::agent_by_key(&state, &key).await?;
    if state.store().team_work(existing.id).await?.is_some() {
        return Err(crossagents_core::CoreError::Conflict("team session directory follows its work group".into()).into());
    }
    // Moving a session out of its project: its own chat directory under the hub home,
    // which a session started in a project never had (made as `create_agent` makes it).
    let own_chat_dir = state.home.join("chats").join(existing.id.to_string());
    let raw_owned = raw.to_owned();
    let cwd = tokio::task::spawn_blocking(move || -> ApiResult<std::path::PathBuf> {
        if std::path::Path::new(&raw_owned) == own_chat_dir {
            std::fs::create_dir_all(&own_chat_dir).map_err(|e| {
                AppError::bad_request(format!("creating {}: {e}", own_chat_dir.display()))
            })?;
        }
        let cwd = dunce::canonicalize(&raw_owned)
            .map_err(|e| AppError::bad_request(format!("cwd {raw_owned:?}: {e}")))?;
        if !cwd.is_dir() {
            return Err(AppError::bad_request(format!(
                "cwd {raw_owned:?} is not a directory"
            )));
        }
        Ok(cwd)
    })
    .await
    .map_err(|e| {
        AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("cwd check task failed: {e}"),
        )
    })??;
    Ok(Json(state.runtime.place(existing.id, &cwd, false).await?))
}

/// What the session works on for a run now.
pub(in crate::api) async fn agent_execution(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<AgentExecutionResponse>> {
    let agent = super::super::agent_by_key(&state, &key).await?;
    let execution = state
        .orchestrator
        .execution_of(agent.id)
        .await?
        .map(|e| AgentExecution {
            run_id: e.claim.run_id,
            run_title: e.run_title,
            task_id: e.claim.task_id,
            task_key: e.task_key,
            role: e.claim.role,
            fresh: e.claim.fresh,
            since: e.claim.since,
        });
    Ok(Json(AgentExecutionResponse { execution }))
}

/// The command that carries the session on in its own CLI. Always 200
/// for a known agent: why it cannot be done is part of the answer.
pub(in crate::api) async fn resume_command(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<crossagents_api_types::ResumeCommandResponse>> {
    let id = resolve_agent_id(&state, &key).await?;
    Ok(Json(state.runtime.resume_command(id).await?))
}

/// The person stops what the session does on a task: the execution ends as interrupted, the
/// session goes back to its workspace (or is archived, an execution session), and the task's
/// issuer is told. Returns the task.
pub(in crate::api) async fn interrupt_execution(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Task>> {
    let agent = super::super::agent_by_key(&state, &key).await?;
    Ok(Json(
        state.orchestrator.interrupt_execution(agent.id).await?,
    ))
}

pub(in crate::api) async fn archive_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<ArchiveAgentRequest>,
) -> ApiResult<Json<Agent>> {
    let id = resolve_agent_id(&state, &key).await?;
    if let Some(work_id) = state.store().team_work(id).await? {
        let work = state.store().get_work(work_id).await?;
        if work.lead == id {
            let work = state.orchestrator.set_work_archived(work_id, req.archived.then(Utc::now)).await?;
            state.bus.publish(EventKind::WorkUpdated { work }).await?;
        } else if work.archived_at.is_some() && !req.archived {
            return Err(crossagents_core::CoreError::Conflict("restore the work group first".into()).into());
        }
    }
    let agent = state.runtime.archive(id, req.archived).await?;
    // A lead keeping an ended run's checkout gives it up while archived.
    let checkout = if req.archived {
        state.orchestrator.lead_left(&agent).await
    } else {
        state.orchestrator.lead_returned(&agent).await
    };
    if let Err(err) = checkout {
        tracing::warn!(agent = %agent.name, error = %err, "cannot update the run checkout");
    }
    Ok(Json(agent))
}

pub(in crate::api) async fn set_model(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SetModelRequest>,
) -> ApiResult<Json<Agent>> {
    let model = req
        .model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty());
    let effort = req.effort.map(|e| e.trim().to_owned());
    let agent = super::super::agent_by_key(&state, &key).await?;
    let speed = compatible_speed(&state, &agent, model.as_deref(), req.speed).await;
    Ok(Json(
        state
            .runtime
            .set_model(agent.id, model, effort, speed)
            .await?,
    ))
}

/// The speed tier to store for a model switch: what was asked for (or the agent's current
/// one), unless the logins report that the model does not offer it, then the standard speed
/// (`Some("")`). `None` leaves the agent's speed alone. A model the logins have not reported
/// yet keeps the speed: the cache may simply not be loaded.
async fn compatible_speed(
    state: &AppState,
    agent: &Agent,
    model: Option<&str>,
    asked: Option<String>,
) -> Option<String> {
    let asked = asked.map(|s| s.trim().to_owned());
    let current = agent
        .config
        .get("speed")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let target = asked.as_deref().or(current).unwrap_or("");
    let model = model.or(agent.model.as_deref());
    if target.is_empty() {
        return asked;
    }
    let Some(model) = model else {
        return asked;
    };
    if !state
        .accounts
        .offered_models(&agent.plugin)
        .await
        .iter()
        .any(|m| m == model)
    {
        return asked;
    }
    let offered = state.accounts.offered_model_speeds(&agent.plugin).await;
    let takes = offered
        .get(model)
        .is_some_and(|speeds| speeds.iter().any(|s| s.id == target));
    if takes { asked } else { Some(String::new()) }
}

pub(in crate::api) async fn stop_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let id = resolve_agent_id(&state, &key).await?;
    state.runtime.stop(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::api) async fn cancel_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let id = resolve_agent_id(&state, &key).await?;
    state.runtime.cancel(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Has the agent summarise its history to free context.
pub(in crate::api) async fn compact_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let id = resolve_agent_id(&state, &key).await?;
    state.runtime.compact(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The slash commands and skills the agent's own CLI brings, when it reports them.
pub(in crate::api) async fn agent_commands(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<AgentCommandsResponse>> {
    let id = resolve_agent_id(&state, &key).await?;
    Ok(Json(state.runtime.commands(id).await?))
}
