use std::collections::HashMap;

use crate::Hub;

use super::{
    Remote,
    store::{
        clean_host_name, normalize_direct_url, normalize_hub_id, normalize_saved,
        resolved_active_host_id, route_identity, validate_client_name, validate_direct_url,
        write_saved_bytes,
    },
    types::{Connection, HostSummary, Pairing, Route, Saved, SavedHost, Tunnel},
};

#[derive(Clone, Debug, Default)]
pub(super) struct HostStats {
    pub hub_id: Option<String>,
    pub os: Option<&'static str>,
    pub raw_host: Option<String>,
    pub rtt_ms: Option<u64>,
    pub waiting_count: u32,
    pub running_count: u32,
}

pub(super) struct HostRuntime {
    pub tunnel: Tunnel,
    pub token: Option<String>,
    pub stats: HostStats,
    pub generation: u64,
    pub worker: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl HostRuntime {
    pub(super) fn connecting(
        generation: u64,
        worker: Option<tauri::async_runtime::JoinHandle<()>>,
    ) -> Self {
        Self {
            tunnel: Tunnel::connecting(),
            token: None,
            stats: HostStats::default(),
            generation,
            worker,
        }
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    pub saved: Saved,
    pub hosts: HashMap<String, HostRuntime>,
    pub revoked_notice: Option<String>,
}

pub(super) fn build_connection(state: &Runtime) -> Connection {
    let active_id = resolved_active_host_id(&state.saved).to_owned();
    let mut hosts = Vec::with_capacity(state.saved.hosts.len());

    for saved_host in &state.saved.hosts {
        let rt = state.hosts.get(&saved_host.id);
        let raw_host = rt
            .and_then(|r| r.stats.raw_host.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| saved_host.pairing.target.host.clone());
        let cleaned = clean_host_name(&raw_host);
        let hub_id = rt
            .and_then(|r| r.stats.hub_id.clone())
            .or_else(|| saved_host.hub_id.clone());
        let (status, path, rtt_ms, reason, stopped, os, waiting_count, running_count) = match rt {
            Some(r) => (
                r.tunnel.status,
                r.tunnel.path,
                r.stats.rtt_ms,
                r.tunnel.reason.clone(),
                if r.tunnel.stopped { Some(true) } else { None },
                r.stats.os,
                r.stats.waiting_count,
                r.stats.running_count,
            ),
            None => ("offline", None, None, None, None, None, 0, 0),
        };
        let via = match saved_host.pairing.route {
            Route::Link { .. } => "link",
            Route::Direct { .. } => "direct",
        };
        hosts.push(HostSummary {
            id: saved_host.id.clone(),
            hub_id,
            name: if cleaned.is_empty() {
                "未命名 Hub".into()
            } else {
                cleaned
            },
            raw_host,
            os,
            status,
            path,
            rtt_ms,
            reason,
            stopped,
            waiting_count,
            running_count,
            via,
            device_name: Some(saved_host.pairing.device_name.clone()),
            device_id: Some(saved_host.pairing.device_id.clone()),
            paired_at: Some(saved_host.pairing.paired_at.clone()),
        });
    }

    Connection {
        active_host_id: active_id,
        hosts,
        client_name: state.saved.client_name.clone(),
        revoked_notice: state.revoked_notice.clone(),
    }
}

impl Remote {
    pub(crate) fn client_name(&self) -> String {
        crate::lock_unpoisoned(&self.state)
            .saved
            .client_name
            .clone()
    }

    pub(super) async fn set_client_name_state(
        &self,
        name: &str,
    ) -> Result<(String, Vec<Hub>), String> {
        let clean = validate_client_name(name)?;
        let _io = self.persist_lock.lock().await;
        let (next_saved, bytes) = {
            let state = crate::lock_unpoisoned(&self.state);
            let mut next_saved = state.saved.clone();
            next_saved.client_name = clean.clone();
            let next_saved = normalize_saved(next_saved);
            let bytes =
                serde_json::to_vec(&next_saved).map_err(|err| format!("无法保存配对设置：{err}"))?;
            (next_saved, bytes)
        };
        write_saved_bytes(self.file.clone(), bytes).await?;

        let hubs = {
            let mut state = crate::lock_unpoisoned(&self.state);
            state.saved = next_saved;
            state
                .saved
                .hosts
                .iter()
                .filter_map(|saved_host| {
                    let rt = state.hosts.get(&saved_host.id)?;
                    let (token, base) = (rt.token.as_ref()?, rt.tunnel.base_url.as_ref()?);
                    Some(Hub {
                        base: base.clone(),
                        token: token.clone(),
                        host_id: saved_host.id.clone(),
                        device_id: saved_host.pairing.device_id.clone(),
                        generation: rt.generation,
                    })
                })
                .collect()
        };
        Ok((clean, hubs))
    }

    pub(super) fn connected_hub(&self, host_id: &str) -> Result<Option<Hub>, String> {
        let state = crate::lock_unpoisoned(&self.state);
        let Some(host) = state.saved.hosts.iter().find(|h| h.id == host_id) else {
            return Err("找不到指定 Hub".into());
        };
        Ok(state.hosts.get(host_id).and_then(|rt| {
            let (token, base) = (rt.token.as_ref()?, rt.tunnel.base_url.as_ref()?);
            Some(Hub {
                base: base.clone(),
                token: token.clone(),
                host_id: host_id.to_owned(),
                device_id: host.pairing.device_id.clone(),
                generation: rt.generation,
            })
        }))
    }

    pub(super) async fn upsert_host_state(
        &self,
        pairing: Pairing,
        hub_id: Option<String>,
    ) -> Result<(String, bool, Vec<String>), String> {
        let new_id = pairing.device_id.clone();
        let new_hub_id = normalize_hub_id(hub_id.as_deref());
        let new_route_id = route_identity(&pairing.route);
        let _io = self.persist_lock.lock().await;
        let (next_saved, bytes, prev_active, old_ids, old_device_ids) = {
            let state = crate::lock_unpoisoned(&self.state);
            let prev_active = resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            let mut first_idx = None;
            let (mut old_ids, mut old_device_ids) = (Vec::new(), Vec::new());
            let mut kept = Vec::with_capacity(next_saved.hosts.len() + 1);
            for existing in next_saved.hosts.drain(..) {
                let existing_hub_id = normalize_hub_id(existing.hub_id.as_deref().or_else(|| {
                    state
                        .hosts
                        .get(&existing.id)
                        .and_then(|rt| rt.stats.hub_id.as_deref())
                }));
                let same_hub = new_hub_id.is_some() && existing_hub_id == new_hub_id;
                let same_device = existing.pairing.device_id == new_id;
                let same_route = route_identity(&existing.pairing.route) == new_route_id;
                if same_hub || same_device || same_route {
                    first_idx.get_or_insert(kept.len());
                    if existing.id != new_id {
                        old_ids.push(existing.id);
                    }
                    if existing.pairing.device_id != new_id {
                        old_device_ids.push(existing.pairing.device_id);
                    }
                } else {
                    kept.push(existing);
                }
            }
            let entry = SavedHost {
                id: new_id.clone(),
                hub_id: new_hub_id,
                pairing,
            };
            match first_idx {
                Some(idx) if idx <= kept.len() => kept.insert(idx, entry),
                _ => kept.push(entry),
            }
            next_saved.hosts = kept;
            next_saved.active_host_id = new_id.clone();
            let next_saved = normalize_saved(next_saved);
            let bytes =
                serde_json::to_vec(&next_saved).map_err(|err| format!("无法保存配对设置：{err}"))?;
            (next_saved, bytes, prev_active, old_ids, old_device_ids)
        };
        write_saved_bytes(self.file.clone(), bytes).await?;
        let active_changed = {
            let mut state = crate::lock_unpoisoned(&self.state);
            for old_id in old_ids {
                if let Some(mut old_rt) = state.hosts.remove(&old_id)
                    && let Some(worker) = old_rt.worker.take()
                {
                    worker.abort();
                }
            }
            state.saved = next_saved;
            prev_active != new_id
        };
        if active_changed {
            self.notify_active_switch();
        }
        Ok((new_id, active_changed, old_device_ids))
    }

    pub(super) async fn switch_host_state(&self, host_id: &str) -> Result<bool, String> {
        let _io = self.persist_lock.lock().await;
        let (next_saved, bytes, changed) = {
            let state = crate::lock_unpoisoned(&self.state);
            if !state.saved.hosts.iter().any(|h| h.id == host_id) {
                return Err("找不到指定 Hub".into());
            }
            let prev_active = resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            next_saved.active_host_id = host_id.to_owned();
            let next_saved = normalize_saved(next_saved);
            let bytes =
                serde_json::to_vec(&next_saved).map_err(|err| format!("无法保存配对设置：{err}"))?;
            (next_saved, bytes, prev_active != host_id)
        };
        write_saved_bytes(self.file.clone(), bytes).await?;
        crate::lock_unpoisoned(&self.state).saved = next_saved;
        if changed {
            self.notify_active_switch();
        }
        Ok(changed)
    }

    pub(super) async fn forget_host_state(
        &self,
        host_id: &str,
    ) -> Result<(SavedHost, bool), String> {
        let _io = self.persist_lock.lock().await;
        let (next_saved, bytes, removed, was_active) = {
            let state = crate::lock_unpoisoned(&self.state);
            let mut next_saved = state.saved.clone();
            let Some(pos) = next_saved.hosts.iter().position(|h| h.id == host_id) else {
                return Err("找不到指定 Hub".into());
            };
            let removed = next_saved.hosts.remove(pos);
            let was_active = resolved_active_host_id(&state.saved) == host_id;
            if was_active {
                next_saved.active_host_id = next_saved
                    .hosts
                    .first()
                    .map(|h| h.id.clone())
                    .unwrap_or_default();
            }
            let next_saved = normalize_saved(next_saved);
            let bytes =
                serde_json::to_vec(&next_saved).map_err(|err| format!("无法保存配对设置：{err}"))?;
            (next_saved, bytes, removed, was_active)
        };
        write_saved_bytes(self.file.clone(), bytes).await?;
        {
            let mut state = crate::lock_unpoisoned(&self.state);
            if let Some(mut rt) = state.hosts.remove(host_id) {
                rt.generation += 1;
                if let Some(worker) = rt.worker.take() {
                    worker.abort();
                }
            }
            state.saved = next_saved;
        }
        if was_active {
            self.notify_active_switch();
        }
        Ok((removed, was_active))
    }

    pub(super) fn resolve_reconnect_target(&self, host_id: &str) -> Result<SavedHost, String> {
        let state = crate::lock_unpoisoned(&self.state);
        state
            .saved
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .cloned()
            .ok_or_else(|| "找不到指定 Hub".into())
    }

    pub(crate) async fn sync_device_meta(&self, host_id: &str, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let _io = self.persist_lock.lock().await;
        let bytes = {
            let mut state = crate::lock_unpoisoned(&self.state);
            let Some(host) = state.saved.hosts.iter_mut().find(|h| h.id == host_id) else {
                return false;
            };
            if host.pairing.device_name == trimmed {
                return false;
            }
            host.pairing.device_name = trimmed.to_owned();
            serde_json::to_vec(&state.saved).ok()
        };
        if let Some(bytes) = bytes {
            let _ = write_saved_bytes(self.file.clone(), bytes).await;
        }
        true
    }

    /// Finds an existing saved host matching either `hub_id` (preferred, survives port changes)
    /// or the normalized `Direct` URL (fallback for hosts saved before `hub_id` existed).
    /// Returns `(host_id, device_id, saved_route_url)` where `saved_route_url` is empty when
    /// the matched host currently uses a Link route.
    pub(crate) fn find_host_by_hub_id_or_direct_url(
        &self,
        hub_id: Option<&str>,
        url: &str,
    ) -> Option<(String, String, String)> {
        let target_hub_id = normalize_hub_id(hub_id);
        let target_url = normalize_direct_url(url);
        let state = crate::lock_unpoisoned(&self.state);
        let matched = target_hub_id
            .as_deref()
            .and_then(|id| {
                state.saved.hosts.iter().find(|h| {
                    normalize_hub_id(h.hub_id.as_deref()).as_deref() == Some(id)
                        || state
                            .hosts
                            .get(&h.id)
                            .and_then(|rt| rt.stats.hub_id.as_deref())
                            == Some(id)
                })
            })
            .or_else(|| {
                state.saved.hosts.iter().find(|h| match &h.pairing.route {
                    Route::Direct { url } => normalize_direct_url(url) == target_url,
                    Route::Link { .. } => false,
                })
            })?;
        let saved_route_url = match &matched.pairing.route {
            Route::Direct { url } => url.clone(),
            Route::Link { .. } => String::new(),
        };
        Some((
            matched.id.clone(),
            matched.pairing.device_id.clone(),
            saved_route_url,
        ))
    }

    /// Updates an existing saved host's Direct route URL (and optional `hub_id`/`hostname`)
    /// in place without creating duplicates. When `activate` is true, also switches
    /// `active_host_id` to `host_id`.
    /// Returns `(updated_pairing, active_changed, route_changed, is_active)`.
    pub(super) async fn update_direct_host_state(
        &self,
        host_id: &str,
        raw_url: &str,
        hub_id: Option<String>,
        live_host: Option<String>,
        activate: bool,
    ) -> Result<(Pairing, bool, bool, bool), String> {
        let clean_url = validate_direct_url(raw_url)?;
        let normalized_hub_id = normalize_hub_id(hub_id.as_deref());
        let normalized_host = live_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let _io = self.persist_lock.lock().await;
        let (pending_save, pairing, active_changed, route_changed, is_active) = {
            let state = crate::lock_unpoisoned(&self.state);
            let prev_active = resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            let Some(saved_host) = next_saved.hosts.iter_mut().find(|h| h.id == host_id) else {
                return Err("找不到指定 Hub".into());
            };
            let mut dirty = false;
            let route_changed = match &saved_host.pairing.route {
                Route::Direct { url } => url != &clean_url,
                Route::Link { .. } => true,
            };
            if route_changed {
                saved_host.pairing.route = Route::Direct { url: clean_url };
                dirty = true;
            }
            if let Some(id) = normalized_hub_id
                && saved_host.hub_id.as_deref() != Some(id.as_str())
            {
                saved_host.hub_id = Some(id);
                dirty = true;
            }
            if let Some(host) = normalized_host
                && saved_host.pairing.target.host != host
            {
                saved_host.pairing.target.host = host;
                dirty = true;
            }
            let pairing = saved_host.pairing.clone();
            let active_changed = activate && prev_active != host_id;
            if activate {
                next_saved.active_host_id = host_id.to_owned();
            }
            let is_active = resolved_active_host_id(&next_saved) == host_id;
            let pending_save = if dirty || active_changed {
                let next_saved = normalize_saved(next_saved);
                let bytes = serde_json::to_vec(&next_saved)
                    .map_err(|err| format!("无法保存配对设置：{err}"))?;
                Some((next_saved, bytes))
            } else {
                None
            };
            (pending_save, pairing, active_changed, route_changed, is_active)
        };
        if let Some((next_saved, bytes)) = pending_save {
            write_saved_bytes(self.file.clone(), bytes).await?;
            crate::lock_unpoisoned(&self.state).saved = next_saved;
        }
        if active_changed {
            self.notify_active_switch();
        }
        Ok((pairing, active_changed, route_changed, is_active))
    }
}
