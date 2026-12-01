use std::collections::HashMap;

use crate::Hub;

use super::{
    Remote,
    store::{
        clean_host_name, client_os, default_device_name, loopback, normalize_alias, normalize_os,
        normalize_saved, persist_saved, resolved_active_host_id, route_endpoint,
    },
    types::{
        Connection, HostSummary, LOCAL_HOST_ID, Pairing, Route, Saved, SavedHost, Tunnel,
        default_local_id,
    },
};

#[derive(Clone, Default)]
pub(super) struct HostStats {
    pub os: Option<&'static str>,
    pub raw_host: Option<String>,
    pub rtt_ms: Option<u64>,
    pub waiting_count: u32,
    pub running_count: u32,
}

pub(super) struct LocalRuntime {
    pub status: &'static str,
    pub reason: Option<String>,
    pub stats: HostStats,
    pub generation: u64,
    pub worker: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl Default for LocalRuntime {
    fn default() -> Self {
        Self {
            status: "connecting",
            reason: None,
            stats: HostStats {
                os: normalize_os(client_os()),
                raw_host: Some(default_device_name()),
                rtt_ms: None,
                waiting_count: 0,
                running_count: 0,
            },
            generation: 0,
            worker: None,
        }
    }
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
    pub local: LocalRuntime,
    pub hosts: HashMap<String, HostRuntime>,
    pub revoked_notice: Option<String>,
}

pub(super) fn build_connection(state: &Runtime) -> Connection {
    let active_id = resolved_active_host_id(&state.saved).to_owned();
    let is_remote = active_id != LOCAL_HOST_ID;
    let local_raw = state
        .local
        .stats
        .raw_host
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_device_name);
    let local_alias = normalize_alias(state.saved.local_alias.as_deref());
    let cleaned_local = clean_host_name(local_alias.as_deref(), &local_raw);

    let mut hosts = Vec::with_capacity(1 + state.saved.hosts.len());
    hosts.push(HostSummary {
        id: LOCAL_HOST_ID.into(),
        kind: "local",
        name: if cleaned_local.is_empty() { "本机".into() } else { cleaned_local },
        raw_host: local_raw,
        alias: local_alias,
        os: state.local.stats.os.or_else(|| normalize_os(client_os())),
        status: state.local.status,
        path: Some("local"),
        rtt_ms: state.local.stats.rtt_ms,
        reason: state.local.reason.clone(),
        stopped: None,
        waiting_count: state.local.stats.waiting_count,
        running_count: state.local.stats.running_count,
        via: None,
        device_name: None,
        device_id: None,
        paired_at: None,
    });

    for saved_host in &state.saved.hosts {
        let rt = state.hosts.get(&saved_host.id);
        let raw_host = rt
            .and_then(|r| r.stats.raw_host.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| saved_host.pairing.target.host.clone());
        let alias = normalize_alias(saved_host.alias.as_deref());
        let cleaned = clean_host_name(alias.as_deref(), &raw_host);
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
        let Route::Link { .. } = saved_host.pairing.route;
        hosts.push(HostSummary {
            id: saved_host.id.clone(),
            kind: "remote",
            name: if cleaned.is_empty() { "远程主机".into() } else { cleaned },
            raw_host,
            alias,
            os,
            status,
            path,
            rtt_ms,
            reason,
            stopped,
            waiting_count,
            running_count,
            via: Some("link"),
            device_name: Some(saved_host.pairing.device_name.clone()),
            device_id: Some(saved_host.pairing.device_id.clone()),
            paired_at: Some(saved_host.pairing.paired_at.clone()),
        });
    }

    let active_remote = is_remote
        .then(|| state.saved.hosts.iter().find(|h| h.id == active_id))
        .flatten();
    Connection {
        mode: if is_remote { "remote" } else { "local" },
        bundled_hub: true,
        active_host_id: active_id,
        hosts,
        default_device_name: default_device_name(),
        remote: active_remote
            .map(|h| h.pairing.clone())
            .or_else(|| state.saved.hosts.first().map(|h| h.pairing.clone())),
        tunnel: active_remote
            .and_then(|h| state.hosts.get(&h.id))
            .map(|r| r.tunnel.clone()),
        revoked_notice: state.revoked_notice.clone(),
    }
}

impl Remote {
    pub(super) fn replace_saved(&self, saved: Saved) -> Result<(), String> {
        let saved = normalize_saved(saved);
        let mut state = self.state.lock().expect("remote state");
        persist_saved(&self.file, &saved)?;
        state.saved = saved;
        Ok(())
    }

    pub(super) fn connected_remote_hub(&self, host_id: &str) -> Result<Option<Hub>, String> {
        let state = self.state.lock().expect("remote state");
        if !state.saved.hosts.iter().any(|h| h.id == host_id) {
            return Err("找不到指定主机".into());
        }
        Ok(state.hosts.get(host_id).and_then(|rt| {
            let (token, port) = (rt.token.as_ref()?, rt.tunnel.local_port?);
            Some(Hub {
                base: loopback(port),
                token: token.clone(),
                remote_host_id: Some(host_id.to_owned()),
                remote_generation: Some(rt.generation),
            })
        }))
    }

    pub(super) fn upsert_host_state(
        &self,
        pairing: Pairing,
    ) -> Result<(String, bool, Vec<String>), String> {
        let new_id = pairing.device_id.clone();
        let new_endpoint = route_endpoint(&pairing.route).to_owned();
        let (active_changed, replaced_device_ids) = {
            let mut state = self.state.lock().expect("remote state");
            let prev_active = resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            let (mut preserved_alias, mut first_idx) = (None, None);
            let (mut old_ids, mut old_device_ids) = (Vec::new(), Vec::new());
            let mut kept = Vec::with_capacity(next_saved.hosts.len() + 1);
            for existing in next_saved.hosts.drain(..) {
                if existing.pairing.device_id == new_id
                    || route_endpoint(&existing.pairing.route) == new_endpoint
                {
                    first_idx.get_or_insert(kept.len());
                    preserved_alias =
                        preserved_alias.or_else(|| normalize_alias(existing.alias.as_deref()));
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
            let entry = SavedHost { id: new_id.clone(), alias: preserved_alias, pairing };
            match first_idx {
                Some(idx) if idx <= kept.len() => kept.insert(idx, entry),
                _ => kept.push(entry),
            }
            next_saved.hosts = kept;
            next_saved.active_host_id = new_id.clone();
            persist_saved(&self.file, &next_saved)?;
            for old_id in old_ids {
                if let Some(mut old_rt) = state.hosts.remove(&old_id)
                    && let Some(worker) = old_rt.worker.take()
                {
                    worker.abort();
                }
            }
            state.saved = next_saved;
            (prev_active != new_id, old_device_ids)
        };
        if active_changed {
            self.notify_active_switch();
        }
        Ok((new_id, active_changed, replaced_device_ids))
    }

    pub(super) fn switch_host_state(&self, host_id: &str) -> Result<bool, String> {
        let (next_saved, changed) = {
            let state = self.state.lock().expect("remote state");
            if host_id != LOCAL_HOST_ID && !state.saved.hosts.iter().any(|h| h.id == host_id) {
                return Err("找不到指定主机".into());
            }
            let prev_active = resolved_active_host_id(&state.saved).to_owned();
            let mut next_saved = state.saved.clone();
            next_saved.active_host_id = host_id.to_owned();
            (next_saved, prev_active != host_id)
        };
        self.replace_saved(next_saved)?;
        if changed {
            self.notify_active_switch();
        }
        Ok(changed)
    }

    pub(super) fn rename_host_state(&self, host_id: &str, alias: &str) -> Result<(), String> {
        let mut state = self.state.lock().expect("remote state");
        let mut next_saved = state.saved.clone();
        if host_id == LOCAL_HOST_ID {
            let raw = state.local.stats.raw_host.as_deref().unwrap_or_default();
            let cleaned_raw = clean_host_name(None, raw);
            next_saved.local_alias =
                normalize_alias(Some(alias)).filter(|val| val != &cleaned_raw);
        } else if let Some(host) = next_saved.hosts.iter_mut().find(|h| h.id == host_id) {
            let raw = state
                .hosts
                .get(host_id)
                .and_then(|r| r.stats.raw_host.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or(&host.pairing.target.host);
            let cleaned_raw = clean_host_name(None, raw);
            host.alias = normalize_alias(Some(alias)).filter(|val| val != &cleaned_raw);
        } else {
            return Err("找不到指定主机".into());
        }
        let next_saved = normalize_saved(next_saved);
        persist_saved(&self.file, &next_saved)?;
        state.saved = next_saved;
        Ok(())
    }

    pub(super) fn forget_host_state(&self, host_id: &str) -> Result<(SavedHost, bool), String> {
        if host_id == LOCAL_HOST_ID {
            return Err("不能移除本机".into());
        }
        let (removed, active_changed) = {
            let mut state = self.state.lock().expect("remote state");
            let mut next_saved = state.saved.clone();
            let Some(pos) = next_saved.hosts.iter().position(|h| h.id == host_id) else {
                return Err("找不到指定主机".into());
            };
            let removed = next_saved.hosts.remove(pos);
            let was_active = resolved_active_host_id(&state.saved) == host_id;
            if was_active {
                next_saved.active_host_id = default_local_id();
            }
            persist_saved(&self.file, &next_saved)?;
            if let Some(mut rt) = state.hosts.remove(host_id) {
                rt.generation += 1;
                if let Some(worker) = rt.worker.take() {
                    worker.abort();
                }
            }
            state.saved = next_saved;
            (removed, was_active)
        };
        if active_changed {
            self.notify_active_switch();
        }
        Ok((removed, active_changed))
    }

    pub(super) fn resolve_reconnect_target(
        &self,
        host_id: Option<&str>,
    ) -> Result<Option<SavedHost>, String> {
        let state = self.state.lock().expect("remote state");
        match host_id {
            Some(LOCAL_HOST_ID) => Ok(None),
            Some(id) => state
                .saved
                .hosts
                .iter()
                .find(|h| h.id == id)
                .cloned()
                .map(Some)
                .ok_or_else(|| "找不到指定主机".into()),
            None => {
                let active_id = resolved_active_host_id(&state.saved);
                if active_id != LOCAL_HOST_ID {
                    Ok(state.saved.hosts.iter().find(|h| h.id == active_id).cloned())
                } else {
                    Ok(state.saved.hosts.first().cloned())
                }
            }
        }
    }

    pub(super) fn resolve_forget_target(&self, host_id: Option<&str>) -> Result<Option<String>, String> {
        let state = self.state.lock().expect("remote state");
        match host_id {
            Some(id) => Ok(Some(id.to_owned())),
            None => {
                let active_id = resolved_active_host_id(&state.saved);
                if active_id != LOCAL_HOST_ID {
                    Ok(Some(active_id.to_owned()))
                } else {
                    Ok(state.saved.hosts.first().map(|h| h.id.clone()))
                }
            }
        }
    }
}
