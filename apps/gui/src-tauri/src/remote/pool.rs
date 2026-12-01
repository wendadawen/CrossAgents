use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;

use crate::Hub;

use super::{
    Remote,
    state::HostStats,
    store::{
        clean_host_name, client_headers, delete_credential_bg, normalize_os, persist_saved,
        resolved_active_host_id,
    },
    types::{
        AgentsPayload, HubInfoPayload, LOCAL_HOST_ID, LandedState, QuestionsPayload, RunsPayload,
        SetHubNameBody, default_local_id,
    },
};

const POLL_TIMEOUT: Duration = Duration::from_secs(3);
const RENAME_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(super) enum PollError {
    Offline(String),
    Unauthorized,
}

pub(super) enum RenameError {
    Unauthorized,
    Other,
}

pub(super) async fn fetch_typed<T: DeserializeOwned>(
    client: &Client,
    hub: &Hub,
    path: &str,
) -> Result<(T, u64), PollError> {
    let url = hub
        .base
        .join(path)
        .map_err(|err| PollError::Offline(err.to_string()))?;
    let started = Instant::now();
    let request = client
        .get(url)
        .bearer_auth(&hub.token)
        .timeout(POLL_TIMEOUT);
    let response = client_headers(request, hub)
        .send()
        .await
        .map_err(|err| PollError::Offline(err.without_url().to_string()))?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(PollError::Unauthorized);
    }
    if !response.status().is_success() {
        return Err(PollError::Offline(format!("HTTP {}", response.status())));
    }
    let body = response
        .json::<T>()
        .await
        .map_err(|err| PollError::Offline(err.to_string()))?;
    Ok((body, elapsed_ms))
}

pub(super) fn extract_info_machine(
    info: &HubInfoPayload,
) -> (Option<&'static str>, Option<String>) {
    let Some(machine) = info.machine.as_ref() else {
        return (None, None);
    };
    let os = machine.os.as_deref().and_then(normalize_os);
    let hostname = machine
        .hostname
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (os, hostname)
}

pub(super) fn compute_fallback_waiting(
    questions: &QuestionsPayload,
    runs: &RunsPayload,
) -> u32 {
    let mut seen_items = HashSet::new();
    let mut approval_run_ids = HashSet::new();
    let mut open_non_notice: u32 = 0;

    for item in &questions.items {
        let is_open = item
            .status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("open"));
        if !is_open {
            continue;
        }
        if item
            .action
            .as_deref()
            .is_some_and(|action| action.eq_ignore_ascii_case("approval"))
            && item.task_id.as_deref().is_none_or(str::is_empty)
            && let Some(run_id) = item.run_id.as_deref().filter(|id| !id.is_empty())
        {
            approval_run_ids.insert(run_id);
        }
        if item
            .kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("notice"))
        {
            continue;
        }
        if item.id.is_empty() || seen_items.insert(item.id.as_str()) {
            open_non_notice = open_non_notice.saturating_add(1);
        }
    }

    let mut waiting_runs: u32 = 0;
    for run in &runs.runs {
        let plan_approval = run
            .config
            .policy
            .plan_approval
            .as_deref()
            .unwrap_or("required");
        let awaits_plan = run.status.eq_ignore_ascii_case("awaiting_approval")
            && plan_approval.eq_ignore_ascii_case("required")
            && !run.config.auto_approve
            && !approval_run_ids.contains(run.id.as_str());
        let is_landed = run.landed.as_ref().is_some_and(LandedState::is_landed);
        let awaits_merge = run.status.eq_ignore_ascii_case("completed")
            && !is_landed
            && !run.in_place
            && !run.nothing_to_land;
        if awaits_plan || awaits_merge {
            waiting_runs = waiting_runs.saturating_add(1);
        }
    }

    open_non_notice.saturating_add(waiting_runs)
}

pub(super) fn compute_fallback_running(runs: &RunsPayload, agents: &AgentsPayload) -> u32 {
    let running_runs = u32::try_from(
        runs.runs
            .iter()
            .filter(|run| {
                run.status.eq_ignore_ascii_case("planning")
                    || run.status.eq_ignore_ascii_case("running")
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    let busy_agents = u32::try_from(
        agents
            .agents
            .iter()
            .filter(|agent| {
                agent.archived_at.is_none()
                    && (agent.status.eq_ignore_ascii_case("running")
                        || agent.status.eq_ignore_ascii_case("starting"))
            })
            .count(),
    )
    .unwrap_or(u32::MAX);
    running_runs.max(busy_agents)
}

pub(super) async fn poll_hub_stats(
    client: &Client,
    hub: &Hub,
    prev: &HostStats,
) -> Result<HostStats, PollError> {
    let (info, rtt_ms) = fetch_typed::<HubInfoPayload>(client, hub, "/v1/info").await?;
    let (os, raw_host) = extract_info_machine(&info);

    if let Some(summary) = info.summary {
        return Ok(HostStats {
            os: os.or(prev.os),
            raw_host: raw_host.or_else(|| prev.raw_host.clone()),
            rtt_ms: Some(rtt_ms),
            waiting_count: summary.waiting_count,
            running_count: summary.running_count,
        });
    }

    let (questions_res, runs_res, agents_res) = tokio::join!(
        fetch_typed::<QuestionsPayload>(client, hub, "/v1/questions"),
        fetch_typed::<RunsPayload>(client, hub, "/v1/runs"),
        fetch_typed::<AgentsPayload>(client, hub, "/v1/agents"),
    );
    if matches!(questions_res, Err(PollError::Unauthorized))
        || matches!(runs_res, Err(PollError::Unauthorized))
        || matches!(agents_res, Err(PollError::Unauthorized))
    {
        return Err(PollError::Unauthorized);
    }

    let questions = questions_res.ok().map(|(v, _)| v);
    let runs = runs_res.ok().map(|(v, _)| v);
    let agents = agents_res.ok().map(|(v, _)| v);

    let waiting_count = match (&questions, &runs) {
        (Some(q), Some(r)) => compute_fallback_waiting(q, r),
        _ => prev.waiting_count,
    };
    let running_count = match (&runs, &agents) {
        (Some(r), Some(a)) => compute_fallback_running(r, a),
        _ => prev.running_count,
    };

    Ok(HostStats {
        os: os.or(prev.os),
        raw_host: raw_host.or_else(|| prev.raw_host.clone()),
        rtt_ms: Some(rtt_ms),
        waiting_count,
        running_count,
    })
}

pub(super) async fn post_hub_name(
    client: &Client,
    hub: &Hub,
    name: &str,
) -> Result<HubInfoPayload, RenameError> {
    let url = hub.base.join("/v1/hub/name").map_err(|_| RenameError::Other)?;
    let request = client
        .post(url)
        .bearer_auth(&hub.token)
        .timeout(RENAME_TIMEOUT)
        .json(&SetHubNameBody { name });
    let response = client_headers(request, hub)
        .send()
        .await
        .map_err(|_| RenameError::Other)?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(RenameError::Unauthorized);
    }
    if !response.status().is_success() {
        return Err(RenameError::Other);
    }
    response
        .json::<HubInfoPayload>()
        .await
        .map_err(|_| RenameError::Other)
}

impl Remote {
    pub(super) fn apply_hub_info_name(&self, hub: &Hub, info: &HubInfoPayload) -> bool {
        let (os, hostname) = extract_info_machine(info);
        let mut state = self.state.lock().expect("remote state");
        if let Some(host_id) = hub.remote_host_id.as_deref() {
            let mut updated = false;
            if let Some(rt) = state.hosts.get_mut(host_id) {
                if let Some(name) = hostname.clone() {
                    rt.stats.raw_host = Some(name);
                    updated = true;
                }
                if let Some(os) = os {
                    rt.stats.os = Some(os);
                }
            }
            if let Some(saved_host) = state.saved.hosts.iter_mut().find(|h| h.id == host_id) {
                let mut dirty = false;
                if let Some(name) = hostname
                    && saved_host.pairing.target.host != name
                {
                    saved_host.pairing.target.host = name;
                    dirty = true;
                }
                if saved_host.alias.take().is_some() {
                    dirty = true;
                }
                if dirty {
                    let _ = persist_saved(&self.file, &state.saved);
                }
                updated = true;
            }
            return updated;
        }
        let mut updated = false;
        if let Some(name) = hostname {
            state.local.stats.raw_host = Some(name);
            updated = true;
        }
        if let Some(os) = os {
            state.local.stats.os = Some(os);
        }
        if state.saved.local_alias.take().is_some() {
            let _ = persist_saved(&self.file, &state.saved);
            updated = true;
        }
        updated
    }

    pub(super) fn apply_remote_poll_stats(
        &self,
        host_id: &str,
        generation: u64,
        stats: HostStats,
    ) -> bool {
        let mut state = self.state.lock().expect("remote state");
        let Some(rt) = state.hosts.get_mut(host_id) else {
            return false;
        };
        if rt.generation != generation {
            return false;
        }
        let live_host = stats
            .raw_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        rt.stats = stats;
        if let Some(live_host) = live_host
            && let Some(saved_host) = state.saved.hosts.iter_mut().find(|h| h.id == host_id)
            && saved_host.pairing.target.host != live_host
        {
            saved_host.pairing.target.host = live_host.clone();
            let cleaned = clean_host_name(None, &live_host);
            if saved_host
                .alias
                .as_deref()
                .is_some_and(|alias| alias == live_host || alias == cleaned)
            {
                saved_host.alias = None;
            }
            let _ = persist_saved(&self.file, &state.saved);
        }
        true
    }

    pub(super) fn handle_revoked(&self, host_id: &str, generation: u64) -> bool {
        let (was_active, device_id) = {
            let mut state = self.state.lock().expect("remote state");
            let Some(rt) = state.hosts.get(host_id) else {
                return false;
            };
            if rt.generation != generation {
                return false;
            }
            let saved_idx = state.saved.hosts.iter().position(|h| h.id == host_id);
            let raw_host = rt
                .stats
                .raw_host
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| saved_idx.map(|i| state.saved.hosts[i].pairing.target.host.as_str()))
                .unwrap_or("远程主机");
            let alias = saved_idx.and_then(|i| state.saved.hosts[i].alias.as_deref());
            let cleaned = clean_host_name(alias, raw_host);
            let display_name = if cleaned.is_empty() {
                "远程主机".to_owned()
            } else {
                cleaned
            };
            if let Some(mut rt) = state.hosts.remove(host_id) {
                rt.generation += 1;
                if let Some(worker) = rt.worker.take() {
                    worker.abort();
                }
            }
            let was_active = resolved_active_host_id(&state.saved) == host_id;
            let removed = saved_idx.map(|i| state.saved.hosts.remove(i));
            if was_active {
                state.saved.active_host_id = default_local_id();
            }
            let _ = persist_saved(&self.file, &state.saved);
            state.revoked_notice = Some(format!("主机「{display_name}」的设备授权已被吊销，已自动移除"));
            (was_active, removed.map(|h| h.pairing.device_id))
        };
        if was_active {
            self.notify_active_switch();
        }
        if let Some(device_id) = device_id {
            delete_credential_bg(device_id);
        }
        true
    }

    pub(super) async fn rename_host_against_hub(
        &self,
        client: &Client,
        host_id: &str,
        hub: Option<Hub>,
        alias: &str,
    ) -> Result<(), String> {
        if host_id != LOCAL_HOST_ID {
            let exists = self
                .state
                .lock()
                .expect("remote state")
                .saved
                .hosts
                .iter()
                .any(|h| h.id == host_id);
            if !exists {
                return Err("找不到指定主机".into());
            }
        }
        let trimmed = alias.trim();
        if let Some(hub) = hub {
            match post_hub_name(client, &hub, trimmed).await {
                Ok(info) => {
                    self.apply_hub_info_name(&hub, &info);
                    return Ok(());
                }
                Err(RenameError::Unauthorized) if hub.remote_host_id.is_some() => {
                    self.unauthorized(&hub);
                    return Ok(());
                }
                Err(_) => {}
            }
        }
        self.rename_host_state(host_id, trimmed)
    }
}
