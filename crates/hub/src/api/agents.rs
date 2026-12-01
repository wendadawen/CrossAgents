use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::Utc;
use crossagents_api_types::{
    AgentCommandsResponse, AgentExecution, AgentExecutionResponse, AgentSettingsRequest,
    ArchiveAgentRequest, CreateAgentRequest, ErrorCode, ListAgentsResponse, RenameAgentRequest,
    SetModelRequest, SetTopicRequest,
};
use crossagents_core::{
    Agent, AgentId, AgentKey, AgentProfile, AgentStatus, CoreError, DriverKind, EventKind, Task,
};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState};

const CURSOR_WINDOWS_GUARD_ERROR: &str = "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)";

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
    let (unusable_res, relations_res) = tokio::join!(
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
    );
    let unusable_map: HashMap<UnusableKey, Option<String>> = unusable_res?.into_iter().collect();
    let relations = relations_res?;
    let mut unusable = Vec::with_capacity(agents.len());
    let mut unguarded = Vec::with_capacity(agents.len());
    let mut now = Vec::with_capacity(agents.len());
    for agent in &agents {
        unguarded.push(crossagents_orchestrator::approval::unguarded(
            agent,
            policy.as_ref(),
        ));
        unusable.push(if agent.archived_at.is_some() {
            None
        } else {
            unusable_map.get(&unusable_key(agent)).cloned().flatten()
        });
        now.push(relations.now.get(&agent.id).cloned());
    }
    Ok(Json(ListAgentsResponse {
        agents,
        unusable,
        unguarded,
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
    for candidate in candidates {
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
    let target_node = req
        .node
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(crate::nodes::builtin::LOCAL));
    let remote_node = match target_node {
        Some(node_key) => Some(
            state
                .remote_nodes
                .resolve_online(node_key)
                .await
                .ok_or_else(|| {
                    AppError::bad_request(format!(
                        "远程节点 {node_key:?} 当前不在线，请先在目标机器连接中心（桌面端打开连接，或命令行运行 `crossagents node join`）"
                    ))
                })?,
        ),
        None => None,
    };
    let target_is_windows = remote_node
        .as_ref()
        .map(|n| n.os.eq_ignore_ascii_case("windows"))
        .unwrap_or(cfg!(windows));
    if target_is_windows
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
    if let Some(node) = &remote_node {
        if !node.plugins.is_empty()
            && !node
                .plugins
                .iter()
                .any(|p| p.name == req.plugin && p.installed)
        {
            let available: Vec<&str> = node
                .plugins
                .iter()
                .filter(|p| p.installed)
                .map(|p| p.name.as_str())
                .collect();
            return Err(AppError::bad_request(format!(
                "节点 {:?} 上未安装插件 {:?}（已安装：{}）",
                node.name,
                req.plugin,
                if available.is_empty() {
                    "无".to_owned()
                } else {
                    available.join(", ")
                }
            )));
        }
    } else {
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
    }
    if let Some(driver) = &req.driver {
        driver.parse::<DriverKind>()?;
    }
    let profile = req.profile.normalized()?;
    if remote_node.is_none()
        && let Some(account) = req.config.get("account").and_then(|v| v.as_str())
    {
        state.accounts.check_binding(&req.plugin, account).await?;
    }
    let id = AgentId::new();
    let mut config = req.config;
    if let Some(raw_val) = config.get("proxy") {
        match raw_val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let normalized = crossagents_drivers::process::normalize_proxy_url(raw)
                    .ok_or_else(|| {
                        let redacted = crossagents_drivers::process::redact_proxy_url(raw);
                        AppError::bad_request(format!(
                            "invalid proxy address {redacted:?} (expected \"direct\", http://host:port or socks5://host:port)"
                        ))
                    })?;
                config["proxy"] = normalized.into();
            }
            None => {
                if let Some(obj) = config.as_object_mut() {
                    obj.remove("proxy");
                }
            }
        }
    }
    let cwd = if let Some(node) = &remote_node {
        if req.worktree == Some(true) {
            return Err(AppError::bad_request(
                "远程节点暂不支持自动创建独立 Git worktree",
            ));
        }
        let raw = req.cwd.trim();
        if raw.is_empty() {
            if let Some(chats) = node.chats_dir.as_deref().filter(|s| !s.is_empty()) {
                let sep = if node.os.eq_ignore_ascii_case("windows") {
                    '\\'
                } else {
                    '/'
                };
                PathBuf::from(format!("{}{sep}{id}", chats.trim_end_matches(['/', '\\'])))
            } else if !node.default_cwd.trim().is_empty() {
                PathBuf::from(node.default_cwd.trim())
            } else {
                PathBuf::from(".")
            }
        } else {
            PathBuf::from(raw)
        }
    } else {
        // No directory: a chat outside any project gets its own under the hub home (by id: the
        // name can change).
        let dir = if req.cwd.trim().is_empty() {
            let dir = state.home.join("chats").join(id.to_string());
            std::fs::create_dir_all(&dir).map_err(|e| {
                AppError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ErrorCode::Internal,
                    format!("creating {}: {e}", dir.display()),
                )
            })?;
            dir
        } else if req.worktree == Some(true) {
            let base = dunce::canonicalize(&req.cwd)
                .map_err(|e| AppError::bad_request(format!("cwd {:?}: {e}", req.cwd)))?;
            if !base.is_dir() {
                return Err(AppError::bad_request(format!(
                    "cwd {:?} is not a directory",
                    req.cwd
                )));
            }
            let short = id.to_string().chars().take(8).collect::<String>();
            let branch = format!("ca/chat-{short}");
            let wt_root = state.home.join("worktrees");
            let wt_dir = wt_root.join(format!("chat-{short}"));
            let base_clone = base.clone();
            let wt_clone = wt_dir.clone();
            let branch_clone = branch.clone();
            let repo_root = tokio::task::spawn_blocking(move || -> Result<String, String> {
                let rev = std::process::Command::new("git")
                    .args([
                        "-C",
                        &base_clone.to_string_lossy(),
                        "rev-parse",
                        "--show-toplevel",
                    ])
                    .output()
                    .map_err(|e| format!("running git: {e}"))?;
                if !rev.status.success() {
                    return Err("该目录不是 Git 仓库，无法创建独立 worktree".into());
                }
                let top = String::from_utf8_lossy(&rev.stdout).trim().to_owned();
                if let Some(parent) = wt_clone.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("creating worktree dir: {e}"))?;
                }
                let add = std::process::Command::new("git")
                    .args([
                        "-C",
                        &top,
                        "worktree",
                        "add",
                        "-b",
                        &branch_clone,
                        &wt_clone.to_string_lossy(),
                        "HEAD",
                    ])
                    .output()
                    .map_err(|e| format!("running git worktree add: {e}"))?;
                if !add.status.success() {
                    let stderr = String::from_utf8_lossy(&add.stderr).trim().to_owned();
                    return Err(format!("创建 Git worktree 失败：{stderr}"));
                }
                Ok(top)
            })
            .await
            .map_err(|e| {
                AppError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ErrorCode::Internal,
                    format!("worktree task: {e}"),
                )
            })?
            .map_err(AppError::bad_request)?;
            if let Some(obj) = config.as_object_mut() {
                obj.insert("worktree_repo".into(), serde_json::Value::String(repo_root));
                obj.insert("worktree_branch".into(), serde_json::Value::String(branch));
            }
            wt_dir
        } else {
            req.cwd.clone().into()
        };
        let cwd = dunce::canonicalize(&dir)
            .map_err(|e| AppError::bad_request(format!("cwd {:?}: {e}", req.cwd)))?;
        if !cwd.is_dir() {
            return Err(AppError::bad_request(format!(
                "cwd {:?} is not a directory",
                req.cwd
            )));
        }
        cwd
    };
    let topic = req
        .topic
        .map(|t| t.trim().chars().take(120).collect::<String>())
        .filter(|t| !t.is_empty());
    let now = Utc::now();
    let agent = Agent {
        node: remote_node.map(|n| n.id),
        id,
        name_source,
        topic,
        archived_at: None,
        home: cwd.clone(),
        name,
        plugin: req.plugin,
        driver: req.driver,
        model: req.model,
        role: req.role.unwrap_or_default(),
        cwd,
        config,
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        profile,
    };
    state.store().insert_agent(&agent).await?;
    state
        .bus
        .publish(EventKind::AgentCreated {
            agent: agent.clone(),
        })
        .await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

pub(super) async fn get_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Agent>> {
    Ok(Json(state.store().get_agent(&AgentKey::parse(&key)).await?))
}

/// Replaces the agent's card (display name, avatar, colour).
pub(super) async fn update_profile(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(profile): Json<AgentProfile>,
) -> ApiResult<Json<Agent>> {
    let profile = profile.normalized()?;
    let mut agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    state
        .store()
        .update_agent_profile(agent.id, &profile)
        .await?;
    agent.profile = profile;
    agent.updated_at = Utc::now();
    state
        .bus
        .publish(EventKind::AgentUpdated {
            agent: agent.clone(),
        })
        .await?;
    Ok(Json(agent))
}

/// `POST /v1/agents/{key}/settings`: which of Claude Code's settings the agent loads, and
/// whether their hooks may run. Persists immediately and stops an idle session asynchronously
/// when a restart is required so the HTTP response never blocks on runtime shutdown.
pub(super) async fn agent_settings(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<AgentSettingsRequest>,
) -> ApiResult<Json<Agent>> {
    let mut agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    if !agent.config.is_object() {
        agent.config = serde_json::json!({});
    }
    let before = agent.config.get("setting_sources").cloned();
    let hooks_before = agent.config.get("allow_hooks").cloned();
    let permission_before = agent.config.get("permission").cloned();
    let proxy_before = agent.config.get("proxy").cloned();
    if let Some(proxy) = req.proxy {
        match proxy.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let normalized = crossagents_drivers::process::normalize_proxy_url(raw)
                    .ok_or_else(|| {
                        let redacted = crossagents_drivers::process::redact_proxy_url(raw);
                        AppError::bad_request(format!(
                            "invalid proxy address {redacted:?} (expected \"direct\", http://host:port or socks5://host:port)"
                        ))
                    })?;
                agent.config["proxy"] = normalized.into();
            }
            None => {
                agent.config.as_object_mut().unwrap().remove("proxy");
            }
        }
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
                agent.config["permission"] = serde_json::to_value(p).expect("permission serializes")
            }
            None => {
                agent.config.as_object_mut().unwrap().remove("permission");
            }
        }
    }
    // Off is the default, so it is stored as absence: one shape for "never chose".
    if let Some(allow) = req.allow_hooks {
        if allow {
            agent.config["allow_hooks"] = true.into();
        } else {
            agent.config.as_object_mut().unwrap().remove("allow_hooks");
        }
    }
    match req.setting_sources {
        None => {
            agent
                .config
                .as_object_mut()
                .unwrap()
                .remove("setting_sources");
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
            agent.config["setting_sources"] = sources.join(",").into();
        }
    }
    state
        .store()
        .update_agent_config(agent.id, &agent.config)
        .await?;
    agent.updated_at = Utc::now();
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
            if let Err(err) = runtime.stop(&AgentKey::Id(agent_id)).await {
                tracing::warn!(%agent_id, error = %err, "failed to stop idle agent after settings change");
            }
        });
    }
    Ok(Json(agent))
}

pub(super) async fn delete_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    state.runtime.stop(&AgentKey::Id(agent.id)).await?;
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

pub(super) async fn start_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Agent>> {
    let agent = state.runtime.start(&AgentKey::parse(&key)).await?;
    Ok(Json(
        state.store().get_agent(&AgentKey::Id(agent.id)).await?,
    ))
}

pub(super) async fn rename_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<RenameAgentRequest>,
) -> ApiResult<Json<Agent>> {
    Ok(Json(
        state
            .runtime
            .rename(&AgentKey::parse(&key), &req.name)
            .await?,
    ))
}

pub(super) async fn set_topic(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SetTopicRequest>,
) -> ApiResult<Json<Agent>> {
    Ok(Json(
        state
            .runtime
            .set_topic(&AgentKey::parse(&key), req.topic)
            .await?,
    ))
}

/// Moves a session to another working directory (rehoming a chat into a project).
pub(super) async fn set_agent_cwd(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<crossagents_api_types::SetCwdRequest>,
) -> ApiResult<Json<Agent>> {
    let raw = req.cwd.trim();
    if raw.is_empty() {
        return Err(AppError::bad_request("cwd must not be empty"));
    }
    let parsed_key = AgentKey::parse(&key);
    let existing = state.store().get_agent(&parsed_key).await?;
    let cwd = if crate::runtime::is_remote_agent(&existing) {
        PathBuf::from(raw)
    } else {
        // Moving a session out of its project: its own chat directory under the hub home,
        // which a session started in a project never had (made as `create_agent` makes it).
        let own_chat_dir = state.home.join("chats").join(existing.id.to_string());
        if PathBuf::from(raw) == own_chat_dir {
            std::fs::create_dir_all(&own_chat_dir).map_err(|e| {
                AppError::bad_request(format!("creating {}: {e}", own_chat_dir.display()))
            })?;
        }
        let cwd = dunce::canonicalize(raw)
            .map_err(|e| AppError::bad_request(format!("cwd {raw:?}: {e}")))?;
        if !cwd.is_dir() {
            return Err(AppError::bad_request(format!(
                "cwd {raw:?} is not a directory"
            )));
        }
        cwd
    };
    Ok(Json(state.runtime.place(&parsed_key, &cwd, false).await?))
}

/// What the session works on for a run now.
pub(super) async fn agent_execution(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<AgentExecutionResponse>> {
    let agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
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
pub(super) async fn resume_command(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<crossagents_api_types::ResumeCommandResponse>> {
    Ok(Json(
        state.runtime.resume_command(&AgentKey::parse(&key)).await?,
    ))
}

/// The person stops what the session does on a task: the execution ends as interrupted, the
/// session goes back to its workspace (or is archived, an execution session), and the task's
/// issuer is told. Returns the task.
pub(super) async fn interrupt_execution(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<Task>> {
    let agent = state.store().get_agent(&AgentKey::parse(&key)).await?;
    Ok(Json(
        state.orchestrator.interrupt_execution(agent.id).await?,
    ))
}

pub(super) async fn archive_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<ArchiveAgentRequest>,
) -> ApiResult<Json<Agent>> {
    let agent = state
        .runtime
        .archive(&AgentKey::parse(&key), req.archived)
        .await?;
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

pub(super) async fn set_model(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Json(req): Json<SetModelRequest>,
) -> ApiResult<Json<Agent>> {
    let model = req
        .model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty());
    let effort = req.effort.map(|e| e.trim().to_owned());
    let key = AgentKey::parse(&key);
    let speed = compatible_speed(&state, &key, model.as_deref(), req.speed).await;
    Ok(Json(
        state.runtime.set_model(&key, model, effort, speed).await?,
    ))
}

/// The speed tier to store for a model switch: what was asked for (or the agent's current
/// one), unless the logins report that the model does not offer it, then the standard speed
/// (`Some("")`). `None` leaves the agent's speed alone. A model the logins have not reported
/// yet keeps the speed: the cache may simply not be loaded.
async fn compatible_speed(
    state: &AppState,
    key: &AgentKey,
    model: Option<&str>,
    asked: Option<String>,
) -> Option<String> {
    let asked = asked.map(|s| s.trim().to_owned());
    let Ok(agent) = state.store().get_agent(key).await else {
        return asked;
    };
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

pub(super) async fn stop_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    state.runtime.stop(&AgentKey::parse(&key)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn cancel_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    state.runtime.cancel(&AgentKey::parse(&key)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Has the agent summarise its history to free context.
pub(super) async fn compact_agent(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    state.runtime.compact(&AgentKey::parse(&key)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The slash commands and skills the agent's own CLI brings, when it reports them.
pub(super) async fn agent_commands(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> ApiResult<Json<AgentCommandsResponse>> {
    Ok(Json(state.runtime.commands(&AgentKey::parse(&key)).await?))
}
