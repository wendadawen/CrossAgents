use std::time::{Duration, Instant};

use reqwest::{Client, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use tauri::AppHandle;

use crate::Hub;

use super::{
    Remote,
    state::HostStats,
    store::{
        clean_host_name, client_headers, delete_credential_bg, normalize_hub_id, normalize_os,
        resolved_active_host_id, write_saved_bytes,
    },
    types::{DevicePayload, HubInfoPayload, RenameDeviceBody, SetHubNameBody},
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
    Forbidden(String),
    Failed(String),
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
    let response = client_headers(request)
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

pub(super) fn extract_info_fields(
    info: &HubInfoPayload,
) -> (Option<String>, Option<&'static str>, Option<String>) {
    let hub_id = normalize_hub_id(info.hub_id.as_deref());
    let Some(machine) = info.machine.as_ref() else {
        return (hub_id, None, None);
    };
    let os = machine.os.as_deref().and_then(normalize_os);
    let hostname = machine
        .hostname
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (hub_id, os, hostname)
}

pub(super) fn stats_from_info(info: &HubInfoPayload, prev: &HostStats, rtt_ms: Option<u64>) -> HostStats {
    let (hub_id, os, raw_host) = extract_info_fields(info);
    let (waiting_count, running_count) = info
        .summary
        .as_ref()
        .map_or((0, 0), |summary| (summary.waiting_count, summary.running_count));
    HostStats {
        hub_id: hub_id.or_else(|| prev.hub_id.clone()),
        os: os.or(prev.os),
        raw_host: raw_host.or_else(|| prev.raw_host.clone()),
        rtt_ms,
        waiting_count,
        running_count,
    }
}

pub(super) async fn poll_hub_stats(
    client: &Client,
    hub: &Hub,
    prev: &HostStats,
) -> Result<HostStats, PollError> {
    let (info, rtt_ms) = fetch_typed::<HubInfoPayload>(client, hub, "/v1/info").await?;
    Ok(stats_from_info(&info, prev, Some(rtt_ms)))
}

#[derive(Deserialize)]
struct HubErrorDetail {
    message: Option<String>,
}

#[derive(Deserialize)]
struct HubErrorEnvelope {
    error: Option<HubErrorDetail>,
}

pub(crate) fn extract_error_message(body: &str) -> Option<String> {
    serde_json::from_str::<HubErrorEnvelope>(body)
        .ok()
        .and_then(|env| env.error?.message)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(super) async fn post_hub_name(
    client: &Client,
    hub: &Hub,
    name: &str,
) -> Result<HubInfoPayload, RenameError> {
    let url = hub
        .base
        .join("/v1/hub/name")
        .map_err(|err| RenameError::Failed(err.to_string()))?;
    let request = client
        .post(url)
        .bearer_auth(&hub.token)
        .timeout(RENAME_TIMEOUT)
        .json(&SetHubNameBody { name });
    let response = client_headers(request)
        .send()
        .await
        .map_err(|err| RenameError::Failed(err.without_url().to_string()))?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(RenameError::Unauthorized);
    }
    let body = response
        .text()
        .await
        .map_err(|err| RenameError::Failed(err.without_url().to_string()))?;
    if status == StatusCode::FORBIDDEN {
        return Err(RenameError::Forbidden(
            extract_error_message(&body)
                .unwrap_or_else(|| "需要该 Hub 的管理员权限才能修改 Hub 名称".into()),
        ));
    }
    if !status.is_success() {
        return Err(RenameError::Failed(
            extract_error_message(&body).unwrap_or_else(|| format!("修改 Hub 名称失败（HTTP {status}）")),
        ));
    }
    serde_json::from_str::<HubInfoPayload>(&body)
        .map_err(|_| RenameError::Failed("Hub 返回了无效的响应".into()))
}

pub(super) async fn post_self_device_name(
    client: &Client,
    hub: &Hub,
    name: &str,
) -> Result<DevicePayload, PollError> {
    let url = hub
        .base
        .join("/v1/devices/self/name")
        .map_err(|err| PollError::Offline(err.to_string()))?;
    let request = client
        .post(url)
        .bearer_auth(&hub.token)
        .timeout(RENAME_TIMEOUT)
        .json(&RenameDeviceBody { name });
    let response = client_headers(request)
        .send()
        .await
        .map_err(|err| PollError::Offline(err.without_url().to_string()))?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(PollError::Unauthorized);
    }
    if !response.status().is_success() {
        return Err(PollError::Offline(format!("HTTP {}", response.status())));
    }
    response
        .json::<DevicePayload>()
        .await
        .map_err(|err| PollError::Offline(err.to_string()))
}

impl Remote {
    pub(super) async fn apply_hub_info(&self, host_id: &str, info: &HubInfoPayload) -> bool {
        let (hub_id, os, hostname) = extract_info_fields(info);
        let _io = self.persist_lock.lock().await;
        let (updated, active_switched, removed_devices, bytes) = {
            let mut state = crate::lock_unpoisoned(&self.state);
            let mut updated = false;
            if let Some(rt) = state.hosts.get_mut(host_id) {
                if let Some(id) = hub_id.clone() {
                    rt.stats.hub_id = Some(id);
                    updated = true;
                }
                if let Some(name) = hostname.clone() {
                    rt.stats.raw_host = Some(name);
                    updated = true;
                }
                if let Some(os) = os {
                    rt.stats.os = Some(os);
                    updated = true;
                }
            }
            let mut dirty = false;
            if let Some(saved_host) = state.saved.hosts.iter_mut().find(|h| h.id == host_id) {
                if let Some(id) = hub_id.clone()
                    && saved_host.hub_id.as_deref() != Some(id.as_str())
                {
                    saved_host.hub_id = Some(id);
                    dirty = true;
                }
                if let Some(name) = hostname
                    && saved_host.pairing.target.host != name
                {
                    saved_host.pairing.target.host = name;
                    dirty = true;
                }
            }
            let mut active_switched = false;
            let mut removed_devices = Vec::new();
            if let Some(ref discovered_hub_id) = hub_id {
                let mut dup_ids = Vec::new();
                state.saved.hosts.retain(|h| {
                    if h.id != host_id && h.hub_id.as_deref() == Some(discovered_hub_id.as_str()) {
                        dup_ids.push(h.id.clone());
                        removed_devices.push(h.pairing.device_id.clone());
                        false
                    } else {
                        true
                    }
                });
                for dup_id in dup_ids {
                    dirty = true;
                    if state.saved.active_host_id == dup_id {
                        state.saved.active_host_id = host_id.to_owned();
                        active_switched = true;
                    }
                    if let Some(mut dup_rt) = state.hosts.remove(&dup_id)
                        && let Some(worker) = dup_rt.worker.take()
                    {
                        worker.abort();
                    }
                }
            }
            let bytes = if dirty {
                updated = true;
                serde_json::to_vec(&state.saved).ok()
            } else {
                None
            };
            (updated, active_switched, removed_devices, bytes)
        };
        if let Some(bytes) = bytes {
            let _ = write_saved_bytes(self.file.clone(), bytes).await;
        }
        if active_switched {
            self.notify_active_switch();
        }
        for dev_id in removed_devices {
            delete_credential_bg(dev_id);
        }
        updated
    }

    pub(super) async fn apply_poll_stats(
        &self,
        host_id: &str,
        generation: u64,
        stats: HostStats,
    ) -> bool {
        let _io = self.persist_lock.lock().await;
        let bytes = {
            let mut state = crate::lock_unpoisoned(&self.state);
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
            let live_hub_id = stats.hub_id.clone();
            rt.stats = stats;
            let mut dirty = false;
            if let Some(saved_host) = state.saved.hosts.iter_mut().find(|h| h.id == host_id) {
                if let Some(live_host) = live_host
                    && saved_host.pairing.target.host != live_host
                {
                    saved_host.pairing.target.host = live_host;
                    dirty = true;
                }
                if let Some(live_hub_id) = live_hub_id
                    && saved_host.hub_id.as_deref() != Some(live_hub_id.as_str())
                {
                    saved_host.hub_id = Some(live_hub_id);
                    dirty = true;
                }
            }
            dirty.then(|| serde_json::to_vec(&state.saved).ok()).flatten()
        };
        if let Some(bytes) = bytes {
            let _ = write_saved_bytes(self.file.clone(), bytes).await;
        }
        true
    }

    pub(super) async fn handle_revoked(&self, host_id: &str, generation: u64) -> bool {
        let _io = self.persist_lock.lock().await;
        let (was_active, device_id, bytes) = {
            let mut state = crate::lock_unpoisoned(&self.state);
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
                .unwrap_or("未命名 Hub");
            let cleaned = clean_host_name(raw_host);
            let display_name = if cleaned.is_empty() {
                "未命名 Hub".to_owned()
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
                state.saved.active_host_id = state
                    .saved
                    .hosts
                    .first()
                    .map(|h| h.id.clone())
                    .unwrap_or_default();
            }
            let bytes = serde_json::to_vec(&state.saved).ok();
            state.revoked_notice = Some(format!(
                "Hub「{display_name}」的客户端授权已被吊销，已自动移除"
            ));
            (was_active, removed.map(|h| h.pairing.device_id), bytes)
        };
        if let Some(bytes) = bytes {
            let _ = write_saved_bytes(self.file.clone(), bytes).await;
        }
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
        name: &str,
    ) -> Result<(), String> {
        let Some(hub) = self.connected_hub(host_id)? else {
            return Err("Hub 当前离线，无法重命名".into());
        };
        match post_hub_name(client, &hub, name.trim()).await {
            Ok(info) => {
                self.apply_hub_info(&hub.host_id, &info).await;
                Ok(())
            }
            Err(RenameError::Unauthorized) => {
                self.unauthorized(&hub).await;
                Err("客户端授权已失效或已被 Hub 吊销".into())
            }
            Err(RenameError::Forbidden(msg)) | Err(RenameError::Failed(msg)) => Err(msg),
        }
    }

    pub(crate) async fn refresh_host_info(
        &self,
        app: &AppHandle,
        client: &Client,
        hub: &Hub,
    ) {
        match fetch_typed::<HubInfoPayload>(client, hub, "/v1/info").await {
            Ok((info, _)) => {
                if self.apply_hub_info(&hub.host_id, &info).await {
                    crate::desktop::refresh_tray(app);
                }
            }
            Err(PollError::Unauthorized) => {
                if self.unauthorized(hub).await {
                    crate::desktop::refresh_tray(app);
                }
            }
            Err(PollError::Offline(_)) => {}
        }
    }
}
