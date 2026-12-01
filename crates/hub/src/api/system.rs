use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crossagents_api_types::{
    API_VERSION, ErrorCode, FEATURES, HealthResponse, HubInfo, ListToolsResponse, UsageGroup,
    UsageResponse,
};
use crossagents_core::{Agent, CoreError, EventKind};
use serde::{Deserialize, Serialize};

use super::{ApiResult, AppError, AppState, VERSION};

pub(super) async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".into(),
        api: API_VERSION.into(),
    })
}

#[derive(Default, Serialize, Deserialize)]
struct MachineConfig {
    #[serde(default)]
    name: String,
}

/// The hub's configured display name from `<home>/machine.json`, falling back to OS hostname.
pub(crate) fn effective_hub_name(home: &std::path::Path) -> String {
    let custom = std::fs::read(home.join("machine.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<MachineConfig>(&bytes).ok())
        .map(|cfg| cfg.name.trim().to_owned())
        .filter(|name| !name.is_empty());
    custom.unwrap_or_else(hostname)
}

fn build_hub_info(state: &AppState) -> HubInfo {
    HubInfo {
        version: VERSION.into(),
        commit: option_env!("CROSSAGENTS_COMMIT").map(str::to_owned),
        debug: cfg!(debug_assertions),
        api: API_VERSION.into(),
        pid: std::process::id(),
        home: state.home.display().to_string(),
        started_at: state.started_at,
        features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
        machine: Some(crossagents_api_types::HubMachine {
            os: crossagents_core::DeviceOs::current(),
            hostname: effective_hub_name(&state.home),
        }),
        fresh_start: state.fresh_start.clone(),
    }
}

pub(super) async fn info(State(state): State<Arc<AppState>>) -> Json<HubInfo> {
    Json(build_hub_info(&state))
}

pub(super) async fn set_hub_name(
    State(state): State<Arc<AppState>>,
    Json(req): Json<crossagents_api_types::SetHubNameRequest>,
) -> ApiResult<Json<HubInfo>> {
    let trimmed = req.name.trim();
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::bad_request("中心名称不能包含控制字符"));
    }
    let name: String = trimmed.chars().take(64).collect();
    let path = state.home.join("machine.json");
    if name.is_empty() {
        if let Err(err) = std::fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                err.to_string(),
            ));
        }
    } else {
        let bytes = serde_json::to_vec_pretty(&MachineConfig { name }).map_err(|e| {
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                e.to_string(),
            )
        })?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, bytes).map_err(|e| {
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                e.to_string(),
            )
        })?;
    }
    let _ = state
        .bus
        .publish(EventKind::NodeChanged { id: "local".into() })
        .await;
    Ok(Json(build_hub_info(&state)))
}

/// This machine's host name, or an empty string when it cannot be read.
fn hostname() -> String {
    let from_env = std::env::var(if cfg!(windows) {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    })
    .ok()
    .map(|v| v.trim().to_owned())
    .filter(|v| !v.is_empty());
    from_env
        .or_else(|| {
            use crossagents_core::process::NoWindow;
            let mut cmd = std::process::Command::new("hostname");
            cmd.no_window();
            cmd.output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_default()
}

pub(super) async fn me(Extension(agent): Extension<Agent>) -> Json<Agent> {
    Json(agent)
}

pub(super) async fn my_tools(
    State(state): State<Arc<AppState>>,
    Extension(agent): Extension<Agent>,
) -> Json<ListToolsResponse> {
    let mut tools = state.orchestrator.tools_for(&agent).await;
    tools.extend(crate::api::nodes::mcp_tools());
    Json(ListToolsResponse { tools })
}

pub(super) async fn call_tool(
    State(state): State<Arc<AppState>>,
    Extension(agent): Extension<Agent>,
    Path(name): Path<String>,
    body: Option<Json<serde_json::Value>>,
) -> ApiResult<Json<serde_json::Value>> {
    let input = body.map(|Json(v)| v).unwrap_or(serde_json::Value::Null);
    tracing::info!(agent = %agent.name, tool = %name, "tool call");
    // Detached: a tool may end the caller's own session (e.g. a reviewer's verdict removes
    // the reviewer), which drops this request. The state change must still finish.
    let state_for_task = state.clone();
    let orchestrator = state.orchestrator.clone();
    let bus = state.bus.clone();
    let (id, tool) = (agent.id, name.clone());
    let call = tokio::spawn(async move {
        let result = if let Some(res) =
            crate::api::nodes::call_mcp_tool(&state_for_task, &name, input.clone()).await
        {
            res
        } else {
            orchestrator.call_tool(&agent, &name, input).await
        };
        // What the agent did is in its round (`agent.round`, rounds.rs). Recorded in the same
        // detached task, so a request that was dropped still counts. An external agent's calls
        // land in its next round, since the hub starts and ends its turns at the reads (rounds.rs).
        if let Err(err) = bus
            .publish(EventKind::AgentToolUsed {
                id,
                tool,
                ok: result.is_ok(),
            })
            .await
        {
            tracing::warn!(error = %err, "cannot record a tool call");
        }
        result
    });
    let result = call
        .await
        .map_err(|e| AppError::from(CoreError::Agent(format!("tool call panicked: {e}"))))?;
    Ok(Json(result?))
}

#[derive(Debug, Deserialize)]
pub(super) struct UsageQuery {
    #[serde(default)]
    by: UsageGroup,
}

pub(super) async fn usage(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UsageQuery>,
) -> ApiResult<Json<UsageResponse>> {
    Ok(Json(
        crate::workspace::usage::compute(state.store().as_ref(), query.by, &state.home).await?,
    ))
}

#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct ShutdownQuery {
    /// Stop the agents too, instead of leaving those in runtime hosts running.
    #[serde(default)]
    stop_agents: bool,
}

pub(super) async fn shutdown(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ShutdownQuery>,
) -> StatusCode {
    tracing::info!(
        stop_agents = query.stop_agents,
        "shutdown requested over the API"
    );
    if query.stop_agents {
        state
            .stop_agents
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    state.shutdown.cancel();
    StatusCode::ACCEPTED
}
