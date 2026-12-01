use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use crossagents_api_types::{
    AccountQuota, AccountUsageGroup, AccountUsageResponse, AnswerRequest, CreateAccountRequest,
    EgressFingerprint, ListAccountsResponse, ListQuestionsResponse, LoginStarted, QuotaResponse,
    SetAccountEgressRequest, UpdateAccountRequest,
};
use crossagents_core::{
    Account, AccountStatus, AgentKey, AgentStatus, CoreError, EventKind, HumanItem,
};
use serde::Deserialize;

use super::{ApiResult, AppError, AppState};

pub(super) async fn list_accounts(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<ListAccountsResponse>> {
    Ok(Json(ListAccountsResponse {
        accounts: state.store().list_accounts().await?,
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct QuestionsQuery {
    /// Only what still waits for the person (default true).
    #[serde(default)]
    all: bool,
}

/// What agents put in front of the person: questions and notices.
pub(super) async fn list_questions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<QuestionsQuery>,
) -> ApiResult<Json<ListQuestionsResponse>> {
    Ok(Json(ListQuestionsResponse {
        items: state.store().list_human_items(!query.all).await?,
    }))
}

pub(super) async fn answer_question(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AnswerRequest>,
) -> ApiResult<Json<HumanItem>> {
    let answer = req.answer.trim().to_owned();
    if answer.is_empty() {
        return Err(AppError::bad_request("the answer is empty"));
    }
    Ok(Json(state.orchestrator.answer_human(&id, answer).await?))
}

pub(super) async fn dismiss_question(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.orchestrator.dismiss_human(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every account with its status, models and agents, read concurrently.
pub(super) async fn quota(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<QuotaResponse>> {
    let accounts = state.store().list_accounts().await?;
    let active_accounts: Vec<Account> = accounts
        .into_iter()
        .filter(|account| {
            let known = state.accounts.provider(&account.provider).is_ok();
            if !known {
                tracing::debug!(
                    account = %account.id,
                    provider = %account.provider,
                    "ignoring account whose provider is no longer built in"
                );
            }
            known
        })
        .collect();
    let agents = state.store().list_agents().await?;
    let mut owners: Vec<(String, Option<String>)> = Vec::new();
    for agent in &agents {
        owners.push((agent.name.clone(), state.accounts.account_for(agent).await));
    }
    let views = futures::future::join_all(active_accounts.into_iter().map(|account| {
        let state = state.clone();
        let users: Vec<String> = owners
            .iter()
            .filter(|(_, id)| id.as_deref() == Some(account.id.as_str()))
            .map(|(name, _)| name.clone())
            .collect();
        async move {
            let (status_res, models_res) = tokio::join!(
                state.accounts.status_for_overview(&account.id),
                state.accounts.models_for_overview(&account.id),
            );
            let status = status_res?;
            let models = models_res?;
            let mut egress = state.accounts.fingerprint(&account.id).await;
            if egress.is_none() {
                let effective = state.accounts.effective_proxy_for(&account);
                if let Some(probe) = state.network.cached_exit_probe(effective.as_deref()).await
                    && probe.ip.is_some()
                {
                    egress = Some(EgressFingerprint {
                        ip: probe.ip,
                        asn: probe.asn,
                        country: probe.country,
                        via_proxy: Some(probe.via_proxy),
                        changed_at: probe.checked_at,
                    });
                }
            }
            let at_risk = state.accounts.risk_reason(&account.id);
            let egress_block = state.accounts.egress_block(&account.id);
            let self_check = state.self_check.account_state(&account.id);
            Ok::<_, CoreError>(AccountQuota {
                account,
                status,
                models,
                agents: users,
                egress,
                at_risk,
                egress_block,
                self_check,
            })
        }
    }))
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(QuotaResponse {
        accounts: views,
        providers: state.accounts.provider_names(),
    }))
}

pub(super) async fn create_account(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateAccountRequest>,
) -> ApiResult<(StatusCode, Json<Account>)> {
    Ok((StatusCode::CREATED, Json(state.accounts.create(req).await?)))
}

pub(super) async fn get_account(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Account>> {
    Ok(Json(state.store().get_account(&id).await?))
}

pub(super) async fn delete_account_route(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.accounts.remove(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn stop_idle_agents_without_own_proxy<F, Fut>(
    state: &Arc<AppState>,
    mut should_stop_account: F,
) where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let Ok(agents) = state.store().list_agents().await else {
        return;
    };
    for mut agent in agents {
        if agent.status != AgentStatus::Idle {
            continue;
        }
        let has_own_proxy = agent
            .config
            .get("proxy")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
        if has_own_proxy {
            continue;
        }
        let acc_id = state.accounts.account_for(&agent).await;
        if should_stop_account(acc_id).await {
            let _ = state.runtime.stop(&AgentKey::Id(agent.id)).await;
            agent.status = AgentStatus::Stopped;
            let _ = state.bus.publish(EventKind::AgentUpdated { agent }).await;
        }
    }
}

pub(super) async fn update_account_route(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateAccountRequest>,
) -> ApiResult<Json<Account>> {
    let relay_changed = req.api.is_some();
    let updated = state.accounts.update(&id, req).await?;
    if relay_changed && updated.id == id {
        // A session reads its endpoint and key when it starts: idle ones on this account
        // start again with the new ones on their next message.
        if let Ok(agents) = state.store().list_agents().await {
            for mut agent in agents {
                if agent.status == AgentStatus::Idle
                    && state.accounts.account_for(&agent).await.as_deref() == Some(id.as_str())
                {
                    let _ = state.runtime.stop(&AgentKey::Id(agent.id)).await;
                    agent.status = AgentStatus::Stopped;
                    let _ = state.bus.publish(EventKind::AgentUpdated { agent }).await;
                }
            }
        }
    }
    if updated.id != id {
        state.self_check.rename_account(&id, &updated.id);
        if let Ok(agents) = state.store().list_agents().await {
            for mut agent in agents {
                if agent.config.get("account").and_then(|v| v.as_str())
                    == Some(updated.id.as_str())
                {
                    if agent.status == AgentStatus::Idle {
                        let _ = state.runtime.stop(&AgentKey::Id(agent.id)).await;
                        agent.status = AgentStatus::Stopped;
                    }
                    let _ = state.bus.publish(EventKind::AgentUpdated { agent }).await;
                }
            }
        }
    }
    Ok(Json(updated))
}

pub(super) async fn self_check_account(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let account = state.store().get_account(&id).await?;
    let registry = state.runtime.plugins();
    let driver = registry
        .get(&account.provider)
        .ok_or_else(|| CoreError::NotFound {
            kind: "plugin",
            id: account.provider.clone(),
        })?;
    // Only the default model: the CLI picks it by itself, and its window is what the
    // account's sessions will most likely run on.
    let model: Option<String> = None;
    let started = state
        .self_check
        .start_for_account(
            state.bus.clone(),
            state.cli_runs.clone(),
            state.accounts.clone(),
            driver,
            account.id,
            model,
        )
        .await;
    if !started {
        return Err(
            CoreError::Conflict("该账号正在自检中，或对应 CLI 尚未就绪".to_owned()).into(),
        );
    }
    Ok(StatusCode::ACCEPTED)
}

/// The person dealt with what paused the account for risk (or it was a false alarm) and
/// turns it back on: the pause and the signals counted so far go, and the next status read
/// is a fresh one. The agents it stopped stay stopped until someone talks to them again.
/// Re-arming an account that is not paused changes nothing but the read.
pub(super) async fn rearm_account(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    state.store().get_account(&id).await?;
    let was_paused = state.accounts.clear_risk(&id).await;
    if was_paused {
        tracing::info!(account = %id, "a person re-armed the account after a risk pause");
    }
    Ok(Json(serde_json::json!({ "rearmed": was_paused })))
}

pub(super) async fn account_status(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<AccountStatus>> {
    Ok(Json(state.accounts.status(&id).await?))
}

#[derive(Debug, Deserialize)]
pub(super) struct AccountUsageQuery {
    #[serde(default)]
    by: AccountUsageGroup,
}

pub(super) async fn account_usage(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<AccountUsageQuery>,
) -> ApiResult<Json<AccountUsageResponse>> {
    Ok(Json(state.accounts.usage(&id, query.by).await?))
}

pub(super) async fn account_models(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<crossagents_core::ModelInfo>>> {
    Ok(Json(state.accounts.models(&id).await?))
}

pub(super) async fn account_login(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<LoginStarted>> {
    Ok(Json(state.accounts.login(&id).await?))
}

pub(super) async fn set_account_egress(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<SetAccountEgressRequest>,
) -> ApiResult<Json<Account>> {
    let proxy_changed = req.proxy.is_some();
    let account = state
        .accounts
        .update_egress(&id, req.proxy, req.egress)
        .await?;
    if proxy_changed {
        stop_idle_agents_without_own_proxy(&state, |acc_id| {
            let matches = acc_id.as_deref() == Some(id.as_str());
            async move { matches }
        })
        .await;
    }
    Ok(Json(account))
}
