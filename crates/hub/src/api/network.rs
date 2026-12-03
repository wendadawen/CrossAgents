use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use chrono::Utc;
use crossagents_api_types::{
    AccountNetworkEntry, EgressCandidate, EgressCandidatesResponse, ExitProbeInfo,
    NetworkOverview, ProbeNetworkRequest, SaveEgressProxyRequest, UpdateNetworkRequest,
};
use crossagents_core::EventKind;

use super::{ApiResult, AppError, AppState, hub_addr, stop_idle_agents_without_own_proxy};

async fn collect_configured_proxies(state: &AppState) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(proxy) = state.network.default_proxy() {
        urls.push(proxy);
    }
    if let Ok(accounts) = state.store().list_accounts().await {
        for account in accounts {
            if let Some(proxy) = account.proxy {
                urls.push(proxy);
            }
        }
    }
    if let Ok(agents) = state.store().list_agents().await {
        for agent in agents {
            if let Some(proxy) = agent.config.get("proxy").and_then(|v| v.as_str()) {
                urls.push(proxy.to_owned());
            }
        }
    }
    urls
}

fn candidate_as_probe(cand: &EgressCandidate) -> ExitProbeInfo {
    ExitProbeInfo {
        ip: cand.ip.clone(),
        country: cand.country.clone(),
        asn: cand.asn.clone(),
        latency_ms: cand.latency_ms,
        via_proxy: cand.value != "direct",
        checked_at: Some(Utc::now()),
        error: cand.error.clone(),
    }
}

async fn resolve_exit_info(
    state: &AppState,
    choice: Option<&str>,
    candidates: &[EgressCandidate],
    account_id: Option<&str>,
) -> Option<ExitProbeInfo> {
    if let Some(cached) = state.network.cached_exit_probe(choice).await {
        return Some(cached);
    }
    let target = state
        .network
        .resolve_probe_target(choice)
        .unwrap_or_else(|| "direct".to_owned());
    if let Some(cand) = candidates
        .iter()
        .find(|c| c.value.eq_ignore_ascii_case(&target))
        && cand.ip.is_some()
    {
        return Some(candidate_as_probe(cand));
    }
    if let Some(id) = account_id
        && let Some(fp) = state.accounts.fingerprint(id).await
        && fp.ip.is_some()
    {
        return Some(ExitProbeInfo {
            ip: fp.ip,
            country: fp.country,
            asn: fp.asn,
            latency_ms: None,
            via_proxy: fp.via_proxy.unwrap_or(false),
            checked_at: fp.changed_at,
            error: None,
        });
    }
    None
}

async fn build_network_overview(
    state: &AppState,
    probe_default_if_missing: bool,
) -> ApiResult<NetworkOverview> {
    let cfg = state.network.config();
    let detected_system_proxy = crossagents_drivers::process::effective_proxy_url(&[]);
    let configured = collect_configured_proxies(state).await;
    let candidates =
        crate::network::egress::discover_candidates(&state.home, state.accounts.echo_url(), &configured)
            .await;
    let default_exit = if let Some(cached) =
        state.network.cached_exit_probe(cfg.default_proxy.as_deref()).await
    {
        Some(cached)
    } else if probe_default_if_missing {
        let probed = state
            .network
            .probe_exit_cached(state.accounts.echo_url(), cfg.default_proxy.as_deref(), false)
            .await;
        Some(probed)
    } else {
        resolve_exit_info(state, cfg.default_proxy.as_deref(), &candidates, None).await
    };

    let stored = state.store().list_accounts().await?;
    let mut accounts = Vec::new();
    for account in stored {
        if state.accounts.provider(&account.provider).is_err() {
            continue;
        }
        let effective_proxy = state.accounts.effective_proxy_for(&account);
        let cn_guard = state.network.cn_guard_enabled(&account.provider);
        let cached_status = state.accounts.cached_status(&account.id);
        let exit = resolve_exit_info(
            state,
            effective_proxy.as_deref(),
            &candidates,
            Some(&account.id),
        )
        .await;
        accounts.push(AccountNetworkEntry {
            account_id: account.id,
            provider: account.provider,
            label: account.label,
            email: cached_status.as_ref().and_then(|s| s.email.clone()),
            plan: cached_status.as_ref().and_then(|s| s.plan.clone()),
            logged_in: cached_status.as_ref().map(|s| s.logged_in),
            proxy: account.proxy,
            effective_proxy,
            cn_guard,
            exit,
        });
    }

    Ok(NetworkOverview {
        default_proxy: cfg.default_proxy,
        detected_system_proxy,
        default_exit,
        cn_guard_providers: cfg.cn_guard_providers,
        candidates,
        accounts,
    })
}

pub(super) async fn get_network(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<NetworkOverview>> {
    Ok(Json(build_network_overview(&state, true).await?))
}

pub(super) async fn update_network(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateNetworkRequest>,
) -> ApiResult<Json<NetworkOverview>> {
    let proxy_changed = req.default_proxy.is_some();
    state
        .network
        .update(req.default_proxy, req.cn_guard_providers)
        .await?;
    if proxy_changed {
        state.accounts.invalidate_for_network_change().await;
        if let Ok(addr) = hub_addr(&state) {
            state.link.reload_for_network(&state, addr).await;
        }
        stop_idle_agents_without_own_proxy(&state, |acc_id| {
            let state = state.clone();
            async move {
                let Some(acc_id) = acc_id else {
                    return true;
                };
                state
                    .store()
                    .get_account(&acc_id)
                    .await
                    .ok()
                    .is_none_or(|acc| acc.proxy.is_none())
            }
        })
        .await;
    }
    let _ = state.bus.publish(EventKind::NetworkChanged).await;
    Ok(Json(build_network_overview(&state, true).await?))
}

pub(super) async fn probe_network(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ProbeNetworkRequest>,
) -> ApiResult<Json<NetworkOverview>> {
    if let Some(account_id) = req.account_id.as_deref() {
        state.accounts.probe_account_exit(account_id, true).await?;
    } else {
        let default_proxy = state.network.default_proxy();
        let default_fut =
            state
                .network
                .probe_exit_cached(state.accounts.echo_url(), default_proxy.as_deref(), true);
        let stored = state.store().list_accounts().await?;
        let active_ids: Vec<String> = stored
            .into_iter()
            .filter(|a| state.accounts.provider(&a.provider).is_ok())
            .map(|a| a.id)
            .collect();
        let accounts_fut = futures::future::join_all(active_ids.into_iter().map(|id| {
            let state = state.clone();
            async move { state.accounts.probe_account_exit(&id, true).await }
        }));
        let _ = tokio::join!(default_fut, accounts_fut);
    }
    Ok(Json(build_network_overview(&state, false).await?))
}

pub(super) async fn egress_candidates(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<EgressCandidatesResponse>> {
    let configured = collect_configured_proxies(&state).await;
    let candidates =
        crate::network::egress::discover_candidates(&state.home, state.accounts.echo_url(), &configured)
            .await;
    Ok(Json(EgressCandidatesResponse { candidates }))
}

pub(super) async fn save_egress_proxy(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveEgressProxyRequest>,
) -> ApiResult<Json<EgressCandidatesResponse>> {
    let home = state.home.clone();
    tokio::task::spawn_blocking(move || crate::network::egress::save_proxy(&home, req))
        .await
        .map_err(|e| AppError::from(crossagents_core::CoreError::Agent(format!("save proxy task failed: {e}"))))??;
    let _ = state.bus.publish(EventKind::NetworkChanged).await;
    egress_candidates(State(state)).await
}
