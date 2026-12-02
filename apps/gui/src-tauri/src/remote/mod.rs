mod commands;
mod pool;
mod state;
mod store;
mod supervisor;
mod tunnel;
mod types;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use tauri::{AppHandle, Manager};

use crate::Hub;

pub use commands::*;
pub(crate) use store::{client_headers, client_os, credential};
pub use types::Connection;
pub(crate) use types::{HubInfoPayload, IssuedPayload};

use state::{Runtime, build_connection};
use store::{clean_host_name as format_host_name, load_saved, resolved_active_host_id};
use types::Tunnel;

pub struct Remote {
    file: PathBuf,
    state: Mutex<Runtime>,
    actions: tokio::sync::Mutex<()>,
    active_switch_tx: tokio::sync::watch::Sender<u64>,
}

impl Remote {
    pub fn from_dir(dir: &Path) -> Self {
        let file = dir.join("remote-v2.json");
        let saved = load_saved(&file);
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
        let remote = app.state::<Self>();
        remote.start_all_supervisors(app);
        let mut switch_rx = remote.subscribe_active_switch();
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            while switch_rx.changed().await.is_ok() {
                let active = app_handle.state::<Self>().active_host_id();
                crate::browser::reconcile_active_host(&app_handle, active.as_deref());
                if let Some(chrome) = app_handle.try_state::<std::sync::Arc<crate::chrome::Chrome>>()
                {
                    chrome.reconcile_active_host(active.as_deref());
                }
            }
        });
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().expect("remote state");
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
        let state = self.state.lock().expect("remote state");
        let active_id = resolved_active_host_id(&state.saved);
        if active_id.is_empty() {
            return Err("尚未连接任何主机".into());
        }
        let host = state
            .saved
            .hosts
            .iter()
            .find(|h| h.id == active_id)
            .ok_or_else(|| "尚未连接任何主机".to_owned())?;
        let rt = state.hosts.get(active_id);
        if let Some(rt) = rt
            && let (Some(token), Some(base)) = (&rt.token, &rt.tunnel.base_url)
        {
            return Ok(Hub {
                base: base.clone(),
                token: token.clone(),
                host_id: active_id.to_owned(),
                device_id: host.pairing.device_id.clone(),
                generation: rt.generation,
            });
        }
        Err(rt
            .and_then(|r| r.tunnel.reason.clone())
            .unwrap_or_else(|| "正在连接主机".into()))
    }

    pub async fn hub(&self) -> Result<Hub, String> {
        self.active_hub().await
    }

    pub fn is_direct_loopback(&self, host_id: &str) -> bool {
        let state = self.state.lock().expect("remote state");
        state
            .saved
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .is_some_and(|h| match &h.pairing.route {
                types::Route::Direct { url } => reqwest::Url::parse(url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .is_some_and(|host| {
                        matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]")
                    }),
                types::Route::Link { .. } => false,
            })
    }

    pub fn unauthorized(&self, hub: &Hub) -> bool {
        self.handle_revoked(&hub.host_id, hub.generation)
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

    pub fn active_host_id(&self) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let active_id = resolved_active_host_id(&state.saved);
        (!active_id.is_empty()).then(|| active_id.to_owned())
    }

    pub(crate) fn is_host_active(&self, host_id: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if resolved_active_host_id(&state.saved) != host_id {
            return false;
        }
        state
            .hosts
            .get(host_id)
            .is_none_or(|rt| !rt.tunnel.stopped)
    }

    pub(crate) fn internal_hub_ports(&self) -> Vec<u16> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut ports = Vec::new();
        for rt in state.hosts.values() {
            if let Some(port) = rt.tunnel.base_url.as_ref().and_then(|u| u.port())
                && !ports.contains(&port)
            {
                ports.push(port);
            }
        }
        for host in &state.saved.hosts {
            if let types::Route::Direct { url } = &host.pairing.route
                && let Ok(parsed) = reqwest::Url::parse(url)
                && let Some(port) = parsed.port()
                && parsed.host_str().is_some_and(crate::browser::is_loopback_host)
                && !ports.contains(&port)
            {
                ports.push(port);
            }
        }
        ports
    }

    #[cfg(test)]
    pub(crate) fn add_test_host(&self, host_id: &str, port: u16, token: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.saved.active_host_id.is_empty() {
            state.saved.active_host_id = host_id.to_owned();
        }
        state.saved.hosts.push(types::SavedHost {
            id: host_id.to_owned(),
            hub_id: Some(format!("hub-{host_id}")),
            pairing: types::Pairing {
                target: types::Target {
                    host: host_id.to_owned(),
                },
                route: types::Route::Direct {
                    url: format!("http://127.0.0.1:{port}"),
                },
                device_name: "test".to_owned(),
                device_id: host_id.to_owned(),
                paired_at: "2026-12-01T00:00:00Z".to_owned(),
            },
        });
        state.hosts.insert(
            host_id.to_owned(),
            state::HostRuntime {
                tunnel: Tunnel {
                    status: "connected",
                    base_url: Some(store::loopback(port)),
                    reason: None,
                    stopped: false,
                    path: Some("direct"),
                },
                token: Some(token.to_owned()),
                stats: state::HostStats::default(),
                generation: 1,
                worker: None,
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn switch_test_host(&self, host_id: Option<&str>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match host_id {
                Some(id) => state.saved.active_host_id = id.to_owned(),
                None => {
                    state.saved.hosts.clear();
                    state.saved.active_host_id.clear();
                    state.hosts.clear();
                }
            }
        }
        self.notify_active_switch();
    }

    pub fn workspace_key(&self) -> Option<String> {
        let state = self.state.lock().expect("remote state");
        let active_id = resolved_active_host_id(&state.saved);
        if active_id.is_empty() {
            return None;
        }
        state
            .saved
            .hosts
            .iter()
            .find(|h| h.id == active_id)
            .map(|h| format!("device:{}", h.pairing.device_id))
    }

    pub fn active_summary(&self) -> Option<(String, bool)> {
        let state = self.state.lock().expect("remote state");
        let active_id = resolved_active_host_id(&state.saved);
        if active_id.is_empty() {
            return None;
        }
        let host = state.saved.hosts.iter().find(|h| h.id == active_id)?;
        let rt = state.hosts.get(active_id);
        let raw_host = rt
            .and_then(|r| r.stats.raw_host.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(&host.pairing.target.host);
        let label = format_host_name(raw_host);
        let label = if label.is_empty() {
            "未命名主机".into()
        } else {
            label
        };
        let connected = rt.is_some_and(|r| r.tunnel.status == "connected");
        Some((label, connected))
    }
}

#[cfg(test)]
mod tests;
