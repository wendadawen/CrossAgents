mod commands;
mod pool;
mod state;
mod store;
mod supervisor;
#[cfg(test)]
mod tests;
mod tunnel;
mod types;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use tauri::{AppHandle, Manager};

use crate::Hub;

pub use commands::*;
#[cfg(test)]
pub(crate) use store::clean_host_name;
pub(crate) use store::client_headers;
#[allow(unused_imports)]
pub(crate) use store::client_os;
#[allow(unused_imports)]
pub use types::{Connection, HostSummary, Target};

use state::{Runtime, build_connection};
use store::{
    clean_host_name as format_host_name, load_or_migrate_saved, loopback, resolved_active_host_id,
};
use types::{HubInfoPayload, LOCAL_HOST_ID, Tunnel};

pub struct Remote {
    file: PathBuf,
    state: Mutex<Runtime>,
    actions: tokio::sync::Mutex<()>,
    active_switch_tx: tokio::sync::watch::Sender<u64>,
}

impl Remote {
    pub fn from_dir(dir: &Path) -> Self {
        let file = dir.join("remote-v2.json");
        let v1_file = dir.join("remote-v1.json");
        let saved = load_or_migrate_saved(&file, &v1_file);
        let (active_switch_tx, _) = tokio::sync::watch::channel(0u64);
        Self {
            file,
            state: Mutex::new(Runtime {
                saved,
                ..Default::default()
            }),
            actions: Default::default(),
            active_switch_tx,
        }
    }

    pub fn new(app: &AppHandle) -> tauri::Result<Self> {
        let dir = app.path().app_data_dir()?;
        Ok(Self::from_dir(&dir))
    }

    pub fn start(app: &AppHandle) {
        app.state::<Self>().start_all_supervisors(app);
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().expect("remote state");
        state.local.generation += 1;
        if let Some(worker) = state.local.worker.take() {
            worker.abort();
        }
        for rt in state.hosts.values_mut() {
            rt.generation += 1;
            if let Some(worker) = rt.worker.take() {
                worker.abort();
            }
            rt.token = None;
            rt.tunnel = Tunnel::offline("已停止".into(), true);
        }
    }

    pub fn status(&self) -> Connection {
        let state = self.state.lock().expect("remote state");
        build_connection(&state)
    }

    pub async fn active_hub(&self) -> Result<Hub, String> {
        let remote_lookup = {
            let state = self.state.lock().expect("remote state");
            let active_id = resolved_active_host_id(&state.saved).to_owned();
            if active_id != LOCAL_HOST_ID {
                let rt = state.hosts.get(&active_id);
                if let Some(rt) = rt
                    && let (Some(token), Some(port)) = (&rt.token, rt.tunnel.local_port)
                {
                    return Ok(Hub {
                        base: loopback(port),
                        token: token.clone(),
                        remote_host_id: Some(active_id),
                        remote_generation: Some(rt.generation),
                    });
                }
                Some(
                    rt.and_then(|r| r.tunnel.reason.clone())
                        .unwrap_or_else(|| "正在连接远程主机".into()),
                )
            } else {
                None
            }
        };
        if let Some(reason) = remote_lookup {
            return Err(reason);
        }
        Hub::discover().await
    }

    pub async fn hub(&self) -> Result<Hub, String> {
        self.active_hub().await
    }

    pub fn unauthorized(&self, hub: &Hub) -> bool {
        if let (Some(host_id), Some(generation)) = (&hub.remote_host_id, hub.remote_generation) {
            self.handle_revoked(host_id, generation)
        } else {
            false
        }
    }

    pub fn note_hub_name_updated(&self, hub: &Hub, response_body: &str) -> bool {
        let Ok(info) = serde_json::from_str::<HubInfoPayload>(response_body) else {
            return false;
        };
        self.apply_hub_info_name(hub, &info)
    }

    pub fn dismiss_revoked_notice(&self) {
        self.state.lock().expect("remote state").revoked_notice = None;
    }

    pub fn subscribe_active_switch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.active_switch_tx.subscribe()
    }

    pub(super) fn notify_active_switch(&self) {
        self.active_switch_tx
            .send_modify(|counter| *counter = counter.wrapping_add(1));
    }

    pub fn workspace_key(&self) -> Option<String> {
        let state = self.state.lock().expect("remote state");
        let active_id = resolved_active_host_id(&state.saved);
        if active_id != LOCAL_HOST_ID {
            return state
                .saved
                .hosts
                .iter()
                .find(|h| h.id == active_id)
                .map(|h| format!("device:{}", h.pairing.device_id));
        }
        crate::hub_home()
            .ok()
            .map(|home| format!("local:{}", home.to_string_lossy()))
    }

    pub fn remote_summary(&self) -> Option<(String, bool)> {
        let state = self.state.lock().expect("remote state");
        let active_id = resolved_active_host_id(&state.saved);
        if active_id == LOCAL_HOST_ID {
            return None;
        }
        let host = state.saved.hosts.iter().find(|h| h.id == active_id)?;
        let rt = state.hosts.get(active_id);
        let raw_host = rt
            .and_then(|r| r.stats.raw_host.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(&host.pairing.target.host);
        let label = format_host_name(host.alias.as_deref(), raw_host);
        let label = if label.is_empty() {
            "远程主机".into()
        } else {
            label
        };
        let connected = rt.is_some_and(|r| r.tunnel.status == "connected");
        Some((label, connected))
    }

    pub fn is_remote(&self) -> bool {
        let state = self.state.lock().expect("remote state");
        resolved_active_host_id(&state.saved) != LOCAL_HOST_ID
    }
}
