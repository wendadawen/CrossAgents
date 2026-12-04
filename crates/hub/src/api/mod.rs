//! Local HTTP API. All business logic lives in the hub; clients only
//! call these routes.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, post, put};
use chrono::{DateTime, Utc};
use crossagents_core::{EventBus, Store};
use crossagents_orchestrator::Orchestrator;
use tokio_util::sync::CancellationToken;
use tower_http::compression::CompressionLayer;

use crate::accounts::Accounts;
use crate::runtime::Runtime;
use crate::runtime::collab::AgentTokens;

mod accounts;
mod agents;
mod background;
mod bytes;
mod devices;
mod error;
mod events;
mod execution;
mod files;
mod git_graph;
mod network;
mod plugins;
mod push;
mod runs;
mod system;
mod terminal;
mod transcript;
mod works;

use accounts::stop_idle_agents_without_own_proxy;
use devices::hub_addr;
pub(crate) use error::{ApiResult, AppError};
pub(crate) use system::effective_hub_name;
pub(crate) use works::resolve_run;

pub(super) const EVENT_PAGE: u32 = 4000;

/// A message with its files, base64 (a third larger than the files themselves). Also the
/// limit for starting a conversation or a run, which carry files the same way.
const MESSAGE_BODY_LIMIT: usize =
    crossagents_api_types::MAX_ATTACHMENTS_TOTAL / 3 * 4 + 1024 * 1024;

pub(crate) struct AppState {
    pub(crate) devices: crate::transport::devices::Devices,
    pub(crate) bus: Arc<EventBus>,
    pub(crate) mcp_evidence: Arc<crate::runtime::mcp_evidence::McpEvidence>,
    pub(crate) runtime: Arc<Runtime>,
    pub(crate) orchestrator: Arc<Orchestrator>,
    pub(crate) accounts: Arc<Accounts>,
    pub(crate) models: Arc<crate::plugins::models::ModelChoice>,
    pub(crate) tokens: Arc<AgentTokens>,
    pub(crate) token: String,
    /// The read-only token (`<home>/token-read`).
    pub(crate) read_token: String,
    pub(crate) home: PathBuf,
    /// The notice of a fresh start (old data moved aside), shown in `/v1/info`.
    pub(crate) fresh_start: Option<String>,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) shutdown: CancellationToken,
    /// Set: stopping the hub stops every agent too. Clear: agents in runtime hosts are
    /// left running for the next hub.
    pub(crate) stop_agents: Arc<std::sync::atomic::AtomicBool>,
    /// The API base URL.
    pub(crate) url: String,
    /// Runs the description's install and upgrade commands, one job per plugin at a time.
    pub(crate) installer: Arc<crate::plugins::install::Installer>,
    /// Looks for the CLIs again and asks their versions, in the background; one probe per
    /// plugin at a time.
    pub(crate) refresher: Arc<crate::plugins::refresh::Refresher>,
    /// What each CLI version did when it ran (`<home>/cli-runs.json`).
    pub(crate) cli_runs: Arc<crate::plugins::cli_runs::CliRuns>,
    /// One short session per plugin on request, to see whether its CLI still talks.
    pub(crate) self_check: Arc<crate::plugins::self_check::SelfCheck>,
    /// The person's terminals on this machine.
    pub(crate) terminals: Arc<crate::workspace::terminal::Terminals>,
    /// The built-in hole-punching entrance.
    pub(crate) link: Arc<crate::transport::link::LinkService>,
    /// Unified network defaults, exit probes, and anti-CN direct protection.
    pub(crate) network: Arc<crate::network::NetworkService>,
    /// Free Web Push (VAPID) notifications for Home-Screen mobile PWAs.
    pub(crate) web_push: Arc<crate::transport::web_push::WebPushService>,
    /// Each agent's conversation as last folded: a request reads only the events after it.
    pub(crate) folds: crate::runtime::transcript::FoldCache,
}

impl AppState {
    pub(crate) fn store(&self) -> &Arc<dyn Store> {
        self.bus.store()
    }
}

pub(crate) fn router(state: Arc<AppState>) -> Router {
    let authed = Router::new()
        .route("/v1/devices", get(devices::list_devices).post(devices::create_device))
        .route("/v1/devices/{id}", delete(devices::revoke_device))
        .route("/v1/devices/{id}/level", post(devices::set_device_level))
        .route("/v1/devices/self/name", post(devices::rename_self_device))
        .route("/v1/link", get(devices::link_status).post(devices::set_link))
        .route("/v1/link/invites", post(devices::create_link_invite))
        .route("/v1/info", get(system::info))
        .route("/v1/hub/name", post(system::set_hub_name))
        .route("/v1/dirs", get(files::list_dirs))
        .route("/v1/agents", get(agents::list_agents).post(agents::create_agent))
        .route("/v1/team-agents", post(agents::create_team_agent))
        .route("/v1/session-candidates", get(agents::session_candidates))
        .route(
            "/v1/agents/{key}",
            get(agents::get_agent).delete(agents::delete_agent),
        )
        .route("/v1/agents/{key}/start", post(agents::start_agent))
        .route("/v1/agents/{key}/stop", post(agents::stop_agent))
        .route("/v1/agents/{key}/cancel", post(agents::cancel_agent))
        .route("/v1/agents/{key}/compact", post(agents::compact_agent))
        .route("/v1/agents/{key}/commands", get(agents::agent_commands))
        .route(
            "/v1/agents/{key}/messages",
            post(transcript::send_message).layer(DefaultBodyLimit::max(MESSAGE_BODY_LIMIT)),
        )
        .route("/v1/agents/{key}/attachments/{id}", get(transcript::get_attachment))
        .route(
            "/v1/agents/{key}/messages/{message_id}",
            delete(transcript::withdraw_message),
        )
        .route(
            "/v1/agents/{key}/messages/{message_id}/send-now",
            post(transcript::send_now_message),
        )
        .route("/v1/agents/{key}/transcript", get(transcript::transcript))
        .route(
            "/v1/agents/{key}/turns/{message_id}/tools/{tool_call_id}",
            get(transcript::tool_call_detail),
        )
        .route(
            "/v1/agents/{key}/turns/{message_id}/diff",
            get(transcript::turn_diff),
        )
        .route("/v1/agents/{key}/settings", post(agents::agent_settings))
        .route("/v1/agents/{key}/model", post(agents::set_model))
        .route("/v1/agents/{key}/name", post(agents::rename_agent))
        .route("/v1/agents/{key}/topic", post(agents::set_topic))
        .route("/v1/agents/{key}/cwd", post(agents::set_agent_cwd))
        .route("/v1/agents/{key}/archive", post(agents::archive_agent))
        .route("/v1/agents/{key}/execution", get(agents::agent_execution))
        .route(
            "/v1/agents/{key}/execution/interrupt",
            post(agents::interrupt_execution),
        )
        .route("/v1/agents/{key}/resume-command", get(agents::resume_command))
        .route("/v1/notes", get(background::list_notes))
        .route("/v1/search/sessions", get(background::search_sessions))
        .route("/v1/background", get(background::background))
        .route(
            "/v1/background/reminders/{id}",
            delete(background::cancel_reminder),
        )
        .route("/v1/plugins", get(plugins::list_plugins))
        .route("/v1/plugins/refresh", post(plugins::refresh_plugins))
        .route("/v1/plugins/{name}/models", post(plugins::set_plugin_models))
        .route("/v1/plugins/{name}/install", post(plugins::install_plugin))
        .route("/v1/plugins/{name}/upgrade", post(plugins::upgrade_plugin))
        .route("/v1/plugins/{name}/self-check", post(plugins::self_check_plugin))
        .route("/v1/usage", get(system::usage))
        .route(
            "/v1/accounts",
            get(accounts::list_accounts).post(accounts::create_account),
        )
        .route("/v1/quota", get(accounts::quota))
        .route("/v1/questions", get(accounts::list_questions))
        .route("/v1/questions/{id}/answer", post(accounts::answer_question))
        .route("/v1/questions/{id}/dismiss", post(accounts::dismiss_question))
        .route(
            "/v1/accounts/{id}",
            get(accounts::get_account).delete(accounts::delete_account_route),
        )
        .route("/v1/accounts/{id}/update", post(accounts::update_account_route))
        .route("/v1/accounts/{id}/self-check", post(accounts::self_check_account))
        .route("/v1/accounts/{id}/status", get(accounts::account_status))
        .route("/v1/accounts/{id}/usage", get(accounts::account_usage))
        .route("/v1/accounts/{id}/models", get(accounts::account_models))
        .route("/v1/accounts/{id}/login", post(accounts::account_login))
        .route("/v1/accounts/{id}/egress", post(accounts::set_account_egress))
        .route("/v1/accounts/{id}/rearm", post(accounts::rearm_account))
        .route("/v1/egress/candidates", get(network::egress_candidates))
        .route("/v1/egress/proxies", post(network::save_egress_proxy))
        .route(
            "/v1/network",
            get(network::get_network).post(network::update_network),
        )
        .route("/v1/network/probe", post(network::probe_network))
        .route("/v1/works", get(works::list_works).post(runs::create_run).layer(DefaultBodyLimit::max(MESSAGE_BODY_LIMIT)))
        .route("/v1/works/{id}", get(works::get_work))
        .route("/v1/works/{id}/rounds", post(works::start_round).layer(DefaultBodyLimit::max(MESSAGE_BODY_LIMIT)))
        .route("/v1/works/{id}/title", post(works::rename_work))
        .route("/v1/works/{id}/archive", post(works::archive_work))
        .route("/v1/works/{id}/team", put(works::update_work_team))
        .route("/v1/works/{id}/team-permission", put(works::update_work_permission))
        .route("/v1/history", get(works::list_history))
        .route("/v1/runs", get(runs::list_runs))
        .route("/v1/runs/{key}", get(runs::get_run).delete(runs::delete_run))
        .route("/v1/runs/{key}/approve", post(runs::approve_run))
        .route("/v1/runs/{key}/reject", post(runs::reject_run))
        .route("/v1/runs/{key}/cancel", post(runs::cancel_run))
        .route("/v1/runs/{key}/land", post(runs::land_run))
        .route("/v1/runs/{key}/policy", post(runs::update_run_policy))
        .route("/v1/runs/{key}/finish", post(runs::finish_run))
        .route("/v1/runs/{key}/apply", post(runs::apply_run))
        .route("/v1/runs/{key}/integration", get(runs::run_integration))
        .route("/v1/runs/{key}/diff", get(runs::run_diff))
        .route("/v1/runs/{key}/trace", get(runs::run_trace))
        .route("/v1/agents/{key}/files/tree", get(files::agent_files_tree))
        .route("/v1/agents/{key}/files/content", get(files::agent_files_content))
        .route("/v1/agents/{key}/files/status", get(files::agent_files_status))
        .route("/v1/agents/{key}/files/search", get(files::agent_files_search))
        .route("/v1/agents/{key}/files/image", get(files::agent_files_image))
        .route("/v1/agents/{key}/files/media", get(files::agent_files_media))
        .route("/v1/agents/{key}/files/resolve", post(files::agent_files_resolve))
        .route("/v1/runs/{key}/files/tree", get(files::run_files_tree))
        .route("/v1/runs/{key}/files/content", get(files::run_files_content))
        .route("/v1/runs/{key}/files/status", get(files::run_files_status))
        .route("/v1/runs/{key}/files/search", get(files::run_files_search))
        .route("/v1/runs/{key}/files/resolve", post(files::run_files_resolve))
        .route(
            "/v1/runs/{key}/tasks/{task}/files/tree",
            get(files::task_files_tree),
        )
        .route(
            "/v1/runs/{key}/tasks/{task}/files/content",
            get(files::task_files_content),
        )
        .route(
            "/v1/runs/{key}/tasks/{task}/files/status",
            get(files::task_files_status),
        )
        .route(
            "/v1/runs/{key}/tasks/{task}/files/search",
            get(files::task_files_search),
        )
        .route(
            "/v1/runs/{key}/tasks/{task}/files/resolve",
            post(files::task_files_resolve),
        )
        .route("/v1/runs/{key}/graph", get(git_graph::run_graph))
        .route("/v1/agents/{key}/graph", get(git_graph::agent_graph))
        .route(
            "/v1/runs/{key}/commits/{sha}/diff",
            get(git_graph::run_commit_diff),
        )
        .route(
            "/v1/agents/{key}/commits/{sha}/diff",
            get(git_graph::agent_commit_diff),
        )
        .route("/v1/git/branches", get(git_graph::git_branches))
        .route("/v1/git/status", get(git_graph::git_status))
        .route("/v1/git/commits/{sha}", get(git_graph::git_commit))
        .route("/v1/git/commits/{sha}/diff", get(git_graph::git_commit_diff))
        .route("/v1/git/graph", get(git_graph::git_graph))
        .route("/v1/events", get(events::events))
        .route("/v1/shutdown", post(system::shutdown))
        .merge(terminal::router())
        .merge(crate::workspace::browser::router())
        .merge(bytes::router())
        .merge(push::router())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            error::require_token,
        ));
    // Routes for agents, authenticated with their per-session token.
    let me = Router::new()
        .route("/v1/me", get(system::me))
        .route("/v1/me/tools", get(system::my_tools))
        .route("/v1/me/tools/{name}", post(system::call_tool))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            error::require_agent_token,
        ));
    Router::new()
        .route("/v1/health", get(system::health))
        .merge(authed)
        .merge(me)
        .layer(CompressionLayer::new().gzip(true))
        .with_state(state)
}

pub(super) fn parse_agent_id(
    key: &str,
) -> Result<crossagents_core::AgentId, crossagents_core::CoreError> {
    key.parse().map_err(|_| crossagents_core::CoreError::NotFound {
        kind: "agent",
        id: key.to_owned(),
    })
}

pub(super) async fn agent_by_key(
    state: &AppState,
    key: &str,
) -> Result<crossagents_core::Agent, crossagents_core::CoreError> {
    state.store().get_agent(parse_agent_id(key)?).await
}
