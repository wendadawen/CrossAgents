use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::Utc;
use crossagents_api_types::{CreateAgentRequest, ErrorCode, ListAgentsResponse};
use crossagents_core::{
    Agent, AgentId, AgentStatus, CoreError, DriverKind, EventKind,
};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState};

mod mcp;
mod settings;

pub(super) use settings::*;

pub(super) const CURSOR_WINDOWS_GUARD_ERROR: &str = "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)";

#[derive(Deserialize)]
pub(super) struct ListAgentsQuery {
    #[serde(default)]
    run: Option<String>,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct UnusableKey {
    plugin: String,
    account: String,
    model: String,
    permission: Option<String>,
}

fn unusable_key(agent: &Agent) -> UnusableKey {
    UnusableKey {
        plugin: agent.plugin.clone(),
        account: agent
            .config
            .get("account")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned(),
        model: agent.model.clone().unwrap_or_default(),
        permission: agent
            .config
            .get("permission")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    }
}

pub(super) async fn list_agents(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ListAgentsQuery>,
) -> ApiResult<Json<ListAgentsResponse>> {
    let policy = if let Some(id) = query.run {
        let run = state
            .store()
            .list_runs()
            .await?
            .into_iter()
            .find(|r| r.id.to_string() == id)
            .ok_or_else(|| CoreError::Conflict("no such run".into()))?;
        Some(run.config.policy)
    } else {
        None
    };
    let agents = state.store().list_agents().await?;
    let mut unique: Vec<(UnusableKey, &Agent)> = Vec::new();
    let mut seen = HashSet::new();
    for agent in &agents {
        if agent.archived_at.is_some() {
            continue;
        }
        let key = unusable_key(agent);
        if seen.insert(key.clone()) {
            unique.push((key, agent));
        }
    }
    let store = state.store().as_ref();
    let (unusable_res, relations_res, activity_res) = tokio::join!(
        futures::future::try_join_all(unique.into_iter().map(|(key, agent)| {
            let policy_ref = policy.as_ref();
            async move {
                let reason =
                    crossagents_orchestrator::approval::unusable_for(store, agent, policy_ref)
                        .await?;
                Ok::<_, CoreError>((key, reason))
            }
        })),
        crossagents_orchestrator::relations::Relations::of(store),
        store.conversation_activity(),
    );
    let unusable_map: HashMap<UnusableKey, Option<String>> = unusable_res?.into_iter().collect();
    let relations = relations_res?;
    let activity = activity_res?;
    let last_activity_at = agents.iter().map(|agent| activity.get(&agent.id).copied()).collect();
    let mut domains = Vec::with_capacity(agents.len());
    let mut team_work_ids = Vec::with_capacity(agents.len());
    let mut unusable = Vec::with_capacity(agents.len());
    let mut unguarded = Vec::with_capacity(agents.len());
    let mut cursor_mcp = Vec::with_capacity(agents.len());
    let mut now = Vec::with_capacity(agents.len());
    let mut delivery = Vec::with_capacity(agents.len());
    for agent in &agents {
        domains.push(state.store().session_domain(agent.id).await?);
        team_work_ids.push(state.store().team_work(agent.id).await?);
        unguarded.push(crossagents_orchestrator::approval::unguarded(
            agent,
            policy.as_ref(),
        ));
        cursor_mcp.push(
            mcp::cursor_mcp_status(&state.runtime, agent, store, policy.as_ref())
                .await?,
        );
        unusable.push(if agent.archived_at.is_some() {
            None
        } else {
            unusable_map.get(&unusable_key(agent)).cloned().flatten()
        });
        now.push(relations.now.get(&agent.id).cloned());
        delivery.push(state.runtime.delivery_state(agent).await);
    }
    Ok(Json(ListAgentsResponse {
        agents,
        domains,
        team_work_ids,
        last_activity_at,
        unusable,
        unguarded,
        cursor_mcp,
        delivery,
        now,
    }))
}

#[derive(Deserialize)]
pub(super) struct SessionCandidatesQuery {
    /// The workspace; absent: the standalone chats, each in its own `<home>/chats/<id>`.
    #[serde(default)]
    repo: Option<String>,
    /// Select a run when a workspace has more than one plan awaiting approval.
    #[serde(default)]
    run: Option<String>,
}

pub(super) async fn session_candidates(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionCandidatesQuery>,
) -> ApiResult<Json<crossagents_api_types::ListSessionCandidatesResponse>> {
    let candidates = match query.repo.as_deref().filter(|r| !r.is_empty()) {
        Some(repo) => {
            state
                .orchestrator
                .session_candidates(std::path::Path::new(repo))
                .await?
        }
        None => {
            state
                .orchestrator
                .chat_candidates(&state.home.join("chats"))
                .await?
        }
    };
    // PlanDock currently asks by workspace. If exactly one plan there awaits approval,
    // its policy is the context in which these candidates would be assigned.
    let policy = if let Some(repo) = query.repo.as_deref().filter(|r| !r.is_empty()) {
        let runs: Vec<_> = state
            .store()
            .list_runs()
            .await?
            .into_iter()
            .filter(|r| {
                r.repo == std::path::Path::new(repo)
                    && r.status == crossagents_core::RunStatus::AwaitingApproval
                    && query.run.as_ref().is_none_or(|id| r.id.to_string() == *id)
            })
            .collect();
        if query.run.is_some() && runs.is_empty() {
            return Err(CoreError::Conflict(
                "no matching plan awaiting approval in this workspace".into(),
            )
            .into());
        }
        if runs
            .iter()
            .skip(1)
            .any(|r| r.config.policy.approvals != runs[0].config.policy.approvals)
        {
            // A workspace-only request cannot identify which plan the GUI is showing.
            // Keep it working with chat context until it can supply the run identifier.
            None
        } else {
            runs.into_iter().next().map(|r| r.config.policy)
        }
    } else {
        None
    };
    let mut sessions = Vec::new();
    let requested_work = if let Some(run) = &query.run {
        let run = state.store().get_run(run.parse().map_err(|_| CoreError::Conflict("invalid run id".into()))?).await?;
        run.work_id
    } else { None };
    for candidate in candidates {
        let domain = state.store().session_domain(candidate.agent.id).await?;
        if let Some(work) = requested_work {
            if domain != crossagents_core::SessionDomain::Team
                || state.store().team_work(candidate.agent.id).await? != Some(work) {
                continue;
            }
        } else if domain != crossagents_core::SessionDomain::Solo {
            continue;
        }
        let unusable = crossagents_orchestrator::approval::unusable_for(
            state.store().as_ref(),
            &candidate.agent,
            policy.as_ref(),
        )
        .await?;
        sessions.push(crossagents_api_types::SessionCandidate {
            can_use: candidate.can_use(),
            unguarded: crossagents_orchestrator::approval::unguarded(
                &candidate.agent,
                policy.as_ref(),
            ),
            reason: candidate.reason.map(|r| r.word().to_owned()),
            unusable,
            agent: candidate.agent,
            state: candidate.state,
            busy_with: candidate.busy_with,
            last_execution: candidate.last_execution,
        });
    }
    Ok(Json(crossagents_api_types::ListSessionCandidatesResponse {
        sessions,
    }))
}

pub(super) async fn create_agent(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateAgentRequest>,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    create_session(&state, req, crossagents_core::SessionDomain::Solo).await
}

pub(super) async fn create_team_agent(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateAgentRequest>,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    create_session(&state, req, crossagents_core::SessionDomain::Team).await
}

async fn create_session(
    state: &AppState,
    req: CreateAgentRequest,
    domain: crossagents_core::SessionDomain,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    if domain == crossagents_core::SessionDomain::Team
        && (req.cwd.trim().is_empty() || req.worktree == Some(true))
    {
        return Err(AppError::bad_request("team sessions need the work group's directory"));
    }
    if cfg!(windows)
        && req.plugin == "cursor"
        && req.config.get("permission").and_then(|v| v.as_str()) == Some("guard")
    {
        return Err(AppError::bad_request(CURSOR_WINDOWS_GUARD_ERROR));
    }
    let (name, name_source) = crate::transport::identity::free_name(
        state.store().as_ref(),
        req.name.as_deref(),
        false,
        &crate::transport::identity::denied_words(state.runtime.plugins()),
    )
    .await?;
    if !state.runtime.plugins().contains(&req.plugin) {
        return Err(AppError::bad_request(format!(
            "unknown plugin {:?} (available: {})",
            req.plugin,
            state.runtime.plugins().names().join(", ")
        )));
    }
    // A CLI older than the description's minimum does not register an agent.
    // A CLI that has not answered its version yet is started as before: unknown is not too old.
    if let Some(driver) = state.runtime.plugins().get(&req.plugin)
        && let Some(status) = driver.cli_status().await
    {
        let version = status
            .located
            .as_ref()
            .and_then(|located| located.version.clone());
        if let Some(config) = state.runtime.plugins().config(&req.plugin)
            && config.too_old(version.as_deref())
        {
            return Err(AppError::bad_request(format!(
                "the {} CLI on this machine is too old (version {}, needs {} or newer): \
                 upgrade it on the Agents page",
                req.plugin,
                version.as_deref().unwrap_or("unknown"),
                config.min_version.as_deref().unwrap_or(""),
            )));
        }
    }
    if let Some(driver) = &req.driver {
        driver.parse::<DriverKind>()?;
    }
    if let Some(account) = req.config.get("account").and_then(|v| v.as_str()) {
        state.accounts.check_binding(&req.plugin, account).await?;
    }
    let id = AgentId::new();
    let mut config = req.config;
    if let Some(config) = config.as_object_mut() {
        // Recruiting metadata belongs to the hub and cannot be supplied by a client.
        config.remove("spawned_by_run");
        config.remove("recruited_for");
    }
    if let Some(raw_proxy) = config.get("proxy").map(|v| v.as_str().map(str::to_owned))
        && let Some(obj) = config.as_object_mut()
    {
        apply_proxy_config(obj, raw_proxy.as_deref())?;
    }
    // No directory: a chat outside any project gets its own under the hub home (by id: the
    // name can change).
    let home = state.home.clone();
    let req_cwd = req.cwd.clone();
    let worktree = req.worktree == Some(true);
    let short = id.to_string().chars().take(8).collect::<String>();
    let (cwd, worktree_meta) = tokio::task::spawn_blocking(
        move || -> Result<(std::path::PathBuf, Option<(String, String)>), AppError> {
            let mut worktree_meta = None;
            let dir = if req_cwd.trim().is_empty() {
                let dir = home.join("chats").join(id.to_string());
                std::fs::create_dir_all(&dir).map_err(|e| {
                    AppError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        ErrorCode::Internal,
                        format!("creating {}: {e}", dir.display()),
                    )
                })?;
                dir
            } else if worktree {
                let base = dunce::canonicalize(&req_cwd)
                    .map_err(|e| AppError::bad_request(format!("cwd {:?}: {e}", req_cwd)))?;
                if !base.is_dir() {
                    return Err(AppError::bad_request(format!(
                        "cwd {:?} is not a directory",
                        req_cwd
                    )));
                }
                let branch = format!("ca/chat-{short}");
                let wt_dir = home.join("worktrees").join(format!("chat-{short}"));
                use crossagents_core::process::{NoWindow, git_program};
                let mut rev_cmd = std::process::Command::new(git_program());
                rev_cmd.args([
                    "-C",
                    &base.to_string_lossy(),
                    "rev-parse",
                    "--show-toplevel",
                ]);
                rev_cmd.no_window();
                let rev = rev_cmd
                    .output()
                    .map_err(|e| AppError::bad_request(format!("running git: {e}")))?;
                if !rev.status.success() {
                    return Err(AppError::bad_request(
                        "该目录不是 Git 仓库，无法创建独立 worktree",
                    ));
                }
                let top = String::from_utf8_lossy(&rev.stdout).trim().to_owned();
                if let Some(parent) = wt_dir.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| AppError::bad_request(format!("creating worktree dir: {e}")))?;
                }
                let mut add_cmd = std::process::Command::new(git_program());
                add_cmd.args([
                    "-C",
                    &top,
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &wt_dir.to_string_lossy(),
                    "HEAD",
                ]);
                add_cmd.no_window();
                let add = add_cmd
                    .output()
                    .map_err(|e| AppError::bad_request(format!("running git worktree add: {e}")))?;
                if !add.status.success() {
                    let stderr = String::from_utf8_lossy(&add.stderr).trim().to_owned();
                    return Err(AppError::bad_request(format!(
                        "创建 Git worktree 失败：{stderr}"
                    )));
                }
                worktree_meta = Some((top, branch));
                wt_dir
            } else {
                std::path::PathBuf::from(&req_cwd)
            };
            let cwd = dunce::canonicalize(&dir)
                .map_err(|e| AppError::bad_request(format!("cwd {:?}: {e}", req_cwd)))?;
            if !cwd.is_dir() {
                return Err(AppError::bad_request(format!(
                    "cwd {:?} is not a directory",
                    req_cwd
                )));
            }
            Ok((cwd, worktree_meta))
        },
    )
    .await
    .map_err(|e| {
        AppError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            format!("prepare cwd task: {e}"),
        )
    })??;
    if let Some((repo_root, branch)) = worktree_meta
        && let Some(obj) = config.as_object_mut()
    {
        obj.insert("worktree_repo".into(), serde_json::Value::String(repo_root));
        obj.insert("worktree_branch".into(), serde_json::Value::String(branch));
    }
    let topic = req
        .topic
        .map(|t| t.trim().chars().take(120).collect::<String>())
        .filter(|t| !t.is_empty());
    let now = Utc::now();
    let agent = Agent {
        id,
        name_source,
        topic,
        archived_at: None,
        home: cwd.clone(),
        name,
        plugin: req.plugin,
        driver: req.driver,
        model: req.model,
        cwd,
        config,
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
    };
    match domain {
        crossagents_core::SessionDomain::Solo => state.store().insert_agent(&agent).await?,
        crossagents_core::SessionDomain::Team => state.store().insert_team_agent(&agent).await?,
    }
    state
        .bus
        .publish(EventKind::AgentCreated {
            agent: agent.clone(),
        })
        .await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

pub(super) fn apply_proxy_config(
    config: &mut serde_json::Map<String, serde_json::Value>,
    raw: Option<&str>,
) -> ApiResult<()> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let normalized =
                crossagents_drivers::process::normalize_proxy_url(raw).ok_or_else(|| {
                    let redacted = crossagents_drivers::process::redact_proxy_url(raw);
                    AppError::bad_request(format!(
                        "invalid proxy address {redacted:?} (expected \"direct\", http://host:port or socks5://host:port)"
                    ))
                })?;
            config.insert("proxy".into(), normalized.into());
        }
        None => {
            config.remove("proxy");
        }
    }
    Ok(())
}

pub(super) async fn resolve_agent_id(state: &AppState, key: &str) -> Result<AgentId, CoreError> {
    Ok(super::agent_by_key(state, key).await?.id)
}

pub(super) async fn get_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Agent>> {
    Ok(Json(super::agent_by_key(&state, &key).await?))
}

pub(super) async fn delete_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let agent = super::agent_by_key(&state, &key).await?;
    if state.store().team_work(agent.id).await?.is_some() {
        return Err(CoreError::Conflict("archive the team session to preserve its work history".into()).into());
    }
    state.runtime.stop(agent.id).await?;
    // A lead keeping an ended run's checkout: the checkout goes with it.
    if let Err(err) = state.orchestrator.lead_left(&agent).await {
        tracing::warn!(agent = %agent.name, error = %err, "cannot remove the run checkout");
    }
    state.store().delete_agent(agent.id).await?;
    state.folds.forget(agent.id);
    if let Err(err) = crate::workspace::attachments::remove(&state.home, agent.id) {
        tracing::warn!(agent = %agent.name, error = %err, "cannot remove the agent's attachments");
    }
    state
        .bus
        .publish(EventKind::AgentRemoved {
            id: agent.id,
            name: agent.name,
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
