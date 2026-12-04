use std::collections::HashSet;
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use crossagents_api_types::{
    API_VERSION, ErrorCode, FEATURES, HealthResponse, HubActivitySummary, HubInfo,
    ListToolsResponse, UsageGroup, UsageResponse,
};
use crossagents_core::tool_lifecycle::{McpRequestId, McpRequestKey, SessionInstanceId};
use crossagents_core::{
    Agent, AgentStatus, CoreError, EventKind, HumanAction, HumanItem, HumanItemKind,
    HumanItemStatus, Run, RunStatus,
};
use serde::{Deserialize, Serialize};

use super::{ApiResult, AppError, AppState};

pub(super) async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".into(),
        api: API_VERSION.into(),
    })
}

/// Authoritative activity counts for the hub, matching `features/wait/model.ts` (`toWaitItems`)
/// as the single source of truth for all desktop, web, and mobile clients.
pub(crate) fn compute_hub_summary(
    items: &[HumanItem],
    runs: &[Run],
    agents: &[Agent],
) -> HubActivitySummary {
    let mut seen_items = HashSet::new();
    let mut approval_run_ids = HashSet::new();
    let mut open_non_notice_items: u32 = 0;

    for item in items {
        if item.status != HumanItemStatus::Open {
            continue;
        }
        if item.action == Some(HumanAction::Approval)
            && item.task_id.is_none()
            && let Some(run_id) = item.run_id
        {
            approval_run_ids.insert(run_id);
        }
        if item.kind == HumanItemKind::Notice {
            continue;
        }
        if seen_items.insert(item.id.as_str()) {
            open_non_notice_items += 1;
        }
    }

    let mut waiting_runs: u32 = 0;
    let mut running_runs: u32 = 0;
    for run in runs {
        let awaits_plan = run.status == RunStatus::AwaitingApproval
            && !run.config.auto_approves()
            && !approval_run_ids.contains(&run.id);
        let awaits_merge = run.awaits_landing();
        if awaits_plan || awaits_merge {
            waiting_runs += 1;
        }
        if matches!(run.status, RunStatus::Planning | RunStatus::Running) {
            running_runs += 1;
        }
    }

    let busy_agents: u32 = agents
        .iter()
        .filter(|a| {
            a.archived_at.is_none()
                && matches!(a.status, AgentStatus::Running | AgentStatus::Starting)
        })
        .count() as u32;

    HubActivitySummary {
        waiting_count: open_non_notice_items + waiting_runs,
        running_count: running_runs.max(busy_agents),
    }
}

#[derive(Default, Serialize, Deserialize)]
struct MachineConfig {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

fn read_or_init_machine_config(home: &std::path::Path) -> MachineConfig {
    let path = home.join("machine.json");
    let mut cfg = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<MachineConfig>(&bytes).ok())
        .unwrap_or_default();
    if cfg.id.trim().is_empty() {
        cfg.id = uuid::Uuid::new_v4().to_string();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&cfg) {
            let _ = crate::paths::write_atomic(&path, &bytes);
        }
    }
    cfg
}

/// The hub's stable `hub_id` and configured display name from `<home>/machine.json`
/// (falling back to OS hostname when `name` is empty).
fn effective_hub_identity_sync(home: &std::path::Path) -> (String, String) {
    let cfg = read_or_init_machine_config(home);
    let custom = cfg.name.trim();
    let name = if custom.is_empty() {
        hostname()
    } else {
        custom.to_owned()
    };
    (cfg.id, name)
}

pub(crate) async fn effective_hub_identity(home: std::path::PathBuf) -> (String, String) {
    tokio::task::spawn_blocking(move || effective_hub_identity_sync(&home))
        .await
        .unwrap_or_default()
}

/// The hub's configured display name from `<home>/machine.json`, falling back to OS hostname.
pub(crate) async fn effective_hub_name(home: std::path::PathBuf) -> String {
    effective_hub_identity(home).await.1
}

async fn build_hub_info(state: &AppState) -> HubInfo {
    let store = state.store();
    let (items, runs, agents) = tokio::join!(
        state.orchestrator.human_items(true),
        store.list_runs(),
        store.list_agents(),
    );
    let summary = match (items, runs, agents) {
        (Ok(items), Ok(mut runs), Ok(agents)) => {
            for run in runs.iter_mut().filter(|run| matches!(run.status, RunStatus::Completed | RunStatus::Failed)) {
                run.delivery = Some(state.orchestrator.project_delivery(run).await);
            }
            Some(compute_hub_summary(&items, &runs, &agents))
        },
        (items, runs, agents) => {
            if let Err(err) = items {
                tracing::warn!(error = %err, "cannot read human items for hub summary");
            }
            if let Err(err) = runs {
                tracing::warn!(error = %err, "cannot read runs for hub summary");
            }
            if let Err(err) = agents {
                tracing::warn!(error = %err, "cannot read agents for hub summary");
            }
            None
        }
    };
    let (hub_id, hub_name) = effective_hub_identity(state.home.clone()).await;
    HubInfo {
        hub_id,
        version: crate::VERSION.into(),
        commit: option_env!("CROSSAGENTS_COMMIT").map(str::to_owned),
        debug: cfg!(debug_assertions),
        api: API_VERSION.into(),
        pid: std::process::id(),
        home: state.home.display().to_string(),
        started_at: state.started_at,
        features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
        machine: Some(crossagents_api_types::HubMachine {
            os: crossagents_core::DeviceOs::current(),
            hostname: hub_name,
        }),
        fresh_start: state.fresh_start.clone(),
        summary,
    }
}

pub(super) async fn info(State(state): State<Arc<AppState>>) -> Json<HubInfo> {
    Json(build_hub_info(&state).await)
}

pub(super) async fn set_hub_name(
    State(state): State<Arc<AppState>>,
    Json(req): Json<crossagents_api_types::SetHubNameRequest>,
) -> ApiResult<Json<HubInfo>> {
    let trimmed = req.name.trim();
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::bad_request("Hub 名称不能包含控制字符"));
    }
    let name: String = trimmed.chars().take(64).collect();
    let home = state.home.clone();
    let hub_id = tokio::task::spawn_blocking(move || -> Result<String, AppError> {
        let mut cfg = read_or_init_machine_config(&home);
        cfg.name = name;
        let path = home.join("machine.json");
        let bytes = serde_json::to_vec_pretty(&cfg).map_err(|e| {
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                e.to_string(),
            )
        })?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::paths::write_atomic(&path, &bytes).map_err(|e| {
            AppError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                e.to_string(),
            )
        })?;
        Ok(cfg.id)
    })
    .await
    .map_err(|e| {
        AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("machine config task failed: {e}"),
        )
    })??;
    let _ = state
        .bus
        .publish(EventKind::HubChanged { id: hub_id })
        .await;
    Ok(Json(build_hub_info(&state).await))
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
    let tools = state.orchestrator.tools_for(&agent).await;
    Json(ListToolsResponse { tools })
}

pub(super) async fn call_tool(
    State(state): State<Arc<AppState>>,
    Extension(agent): Extension<Agent>,
    Extension(session_instance_id): Extension<Option<SessionInstanceId>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Option<Json<serde_json::Value>>,
) -> ApiResult<Response> {
    const REQUEST_ID_HEADER: &str = "x-crossagents-mcp-request-id";
    const OUTCOME_HEADER: &str = "x-crossagents-mcp-outcome";
    let request_id = match headers.get(REQUEST_ID_HEADER) {
        Some(header) => header
            .to_str()
            .ok()
            .and_then(|value| {
                serde_json::from_value::<McpRequestId>(serde_json::Value::String(value.to_owned()))
                    .ok()
            })
            .ok_or_else(|| AppError::bad_request("invalid MCP request id"))?,
        None => McpRequestId::new(),
    };
    let wire_id = serde_json::to_value(request_id)
        .map_err(|err| CoreError::Storage(format!("cannot serialize MCP request id: {err}")))?;
    let wire_id = wire_id.as_str().ok_or_else(|| {
        CoreError::Storage("MCP request id did not serialize as a string".into())
    })?;
    let request_header = HeaderValue::from_str(wire_id)
        .map_err(|err| CoreError::Storage(format!("cannot encode MCP request id: {err}")))?;
    let input = body.map(|Json(v)| v).unwrap_or(serde_json::Value::Null);
    let key = McpRequestKey {
        agent_id: agent.id,
        session_instance_id,
        request_id,
    };
    let (result, outcome) = state
        .mcp_evidence
        .call(state.orchestrator.clone(), agent, key, name, input)
        .await;
    let outcome_header = serde_json::to_string(&outcome)
        .map_err(|err| CoreError::OutcomeUnknown(format!("cannot serialize MCP outcome: {err}")))
        .and_then(|wire| {
            HeaderValue::from_str(&wire).map_err(|err| {
                CoreError::OutcomeUnknown(format!("cannot encode MCP outcome: {err}"))
            })
        });
    let mut response = match outcome_header {
        Ok(header) => {
            let mut response = match result {
                Ok(value) => Json(value).into_response(),
                Err(error) => AppError::from(error).into_response(),
            };
            response.headers_mut().insert(OUTCOME_HEADER, header);
            response
        }
        Err(error) => AppError::from(error).into_response(),
    };
    response.headers_mut().insert(REQUEST_ID_HEADER, request_header);
    Ok(response)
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use chrono::Utc;
    use crossagents_core::{
        AgentId, LandMode, Landing, NameSource, PlanApproval, RunConfig, RunId, RunMode, RunPolicy, TaskId,
        WorkspaceVcs,
    };

    use super::*;

    fn mk_agent(status: AgentStatus, archived: bool) -> Agent {
        let now = Utc::now();
        Agent {
            id: AgentId::new(),
            name: "a".into(),
            name_source: NameSource::Chosen,
            plugin: "claude".into(),
            driver: None,
            model: None,
            home: PathBuf::from("."),
            cwd: PathBuf::from("."),
            config: serde_json::json!({}),
            status,
            created_at: now,
            updated_at: now,
            topic: None,
            archived_at: archived.then_some(now),
        }
    }

    fn mk_item(
        id: &str,
        kind: HumanItemKind,
        status: HumanItemStatus,
        action: Option<HumanAction>,
        run_id: Option<RunId>,
        task_id: Option<TaskId>,
    ) -> HumanItem {
        HumanItem {
            id: id.into(),
            kind,
            from: AgentId::new(),
            run_id,
            task_id,
            text: "text".into(),
            detail: None,
            options: Vec::new(),
            default: None,
            timeout_at: None,
            status,
            answer: None,
            answered_at: None,
            action,
            created_at: Utc::now(),
        }
    }

    fn mk_run(status: RunStatus) -> Run {
        let now = Utc::now();
        let worker = AgentId::new();
        Run {
            origin_chat_id: None,
            work_id: None,
            continuation: None,
            id: RunId::new(),
            title: "run".into(),
            request: "req".into(),
            planner: worker,
            status,
            config: RunConfig {
                worker,
                reviewer: None,
                auto_approve: false,
                max_attempts: RunConfig::DEFAULT_MAX_ATTEMPTS,
                team: vec![worker],
                policy: RunPolicy::default(),
            },
            repo: PathBuf::from("."),
            base_branch: "main".into(),
            branch: "ca/run".into(),
            mode: RunMode::worktree(),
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
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn compute_hub_summary_excludes_open_notices() {
        let notice = mk_item(
            "n1",
            HumanItemKind::Notice,
            HumanItemStatus::Open,
            None,
            None,
            None,
        );
        let answered_q = mk_item(
            "q1",
            HumanItemKind::Question,
            HumanItemStatus::Answered,
            None,
            None,
            None,
        );
        assert_eq!(
            compute_hub_summary(&[notice, answered_q], &[], &[]),
            HubActivitySummary {
                waiting_count: 0,
                running_count: 0,
            }
        );
    }

    #[test]
    fn compute_hub_summary_counts_open_questions() {
        let q = mk_item(
            "q1",
            HumanItemKind::Question,
            HumanItemStatus::Open,
            None,
            None,
            None,
        );
        assert_eq!(compute_hub_summary(&[q], &[], &[]).waiting_count, 1);
    }

    #[test]
    fn compute_hub_summary_deduplicates_run_approval_and_awaiting_approval() {
        let run = mk_run(RunStatus::AwaitingApproval);
        let approval = mk_item(
            "a1",
            HumanItemKind::Question,
            HumanItemStatus::Open,
            Some(HumanAction::Approval),
            Some(run.id),
            None,
        );
        // Open approval item for run_id (without task_id) + AwaitingApproval run counts as 1, not 2.
        assert_eq!(
            compute_hub_summary(&[approval], std::slice::from_ref(&run), &[]).waiting_count,
            1
        );
        // Task-scoped approval does NOT suppress run-level plan approval.
        let task_approval = mk_item(
            "a2",
            HumanItemKind::Question,
            HumanItemStatus::Open,
            Some(HumanAction::Approval),
            Some(run.id),
            Some(TaskId::new()),
        );
        assert_eq!(
            compute_hub_summary(&[task_approval], &[run], &[]).waiting_count,
            2
        );
    }

    #[test]
    fn compute_hub_summary_ignores_paused_runs() {
        let paused = mk_run(RunStatus::Paused);
        assert_eq!(compute_hub_summary(&[], &[paused], &[]).waiting_count, 0);
    }

    #[test]
    fn compute_hub_summary_respects_auto_approve_and_plan_approval_auto() {
        let mut legacy_auto = mk_run(RunStatus::AwaitingApproval);
        legacy_auto.config.auto_approve = true;

        let mut policy_auto = mk_run(RunStatus::AwaitingApproval);
        policy_auto.config.policy.plan_approval = PlanApproval::Auto;

        let manual = mk_run(RunStatus::AwaitingApproval);

        assert_eq!(
            compute_hub_summary(&[], &[legacy_auto, policy_auto], &[]).waiting_count,
            0
        );
        assert_eq!(compute_hub_summary(&[], &[manual], &[]).waiting_count, 1);
    }

    #[test]
    fn compute_hub_summary_handles_completed_awaits_merge_conditions() {
        let mut awaits = mk_run(RunStatus::Completed);
        awaits.delivery = Some(crossagents_core::RunDelivery {
            state: crossagents_core::RunDeliveryState::Pending,
            reference: Some("round".into()),
            target: Some("main".into()),
            version: None,
            verification: crossagents_core::RunVerification::Unverified,
        });
        let mut failed_with_work = awaits.clone();
        failed_with_work.status = RunStatus::Failed;
        assert_eq!(compute_hub_summary(&[], &[failed_with_work], &[]).waiting_count, 1);

        let mut landed = mk_run(RunStatus::Completed);
        landed.landed = Some(Landing {
            mode: LandMode::Merge,
            by: "person".into(),
            reference: "abc123".into(),
            at: Utc::now(),
        });

        let mut in_place_run = mk_run(RunStatus::Completed);
        in_place_run.mode = RunMode::in_place(WorkspaceVcs::None);

        let mut nothing = mk_run(RunStatus::Completed);
        nothing.nothing_to_land = true;

        assert_eq!(compute_hub_summary(&[], &[awaits], &[]).waiting_count, 1);
        assert_eq!(
            compute_hub_summary(&[], &[landed, in_place_run, nothing], &[]).waiting_count,
            0
        );
    }

    #[test]
    fn compute_hub_summary_running_count_uses_max_and_ignores_archived_agents() {
        let agents = vec![
            mk_agent(AgentStatus::Running, false),
            mk_agent(AgentStatus::Starting, false),
            mk_agent(AgentStatus::Running, true),
            mk_agent(AgentStatus::Idle, false),
        ];
        let one_run = vec![mk_run(RunStatus::Running)];
        assert_eq!(compute_hub_summary(&[], &one_run, &agents).running_count, 2);

        let three_runs = vec![
            mk_run(RunStatus::Planning),
            mk_run(RunStatus::Running),
            mk_run(RunStatus::Running),
        ];
        assert_eq!(
            compute_hub_summary(&[], &three_runs, &agents).running_count,
            3
        );
    }
}
