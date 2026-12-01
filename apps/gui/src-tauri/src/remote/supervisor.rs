use std::{collections::HashMap, time::Duration};

use reqwest::Client;
use tauri::{AppHandle, Manager};

use crate::Hub;

use super::{
    Remote,
    pool::{PollError, poll_hub_stats},
    state::{HostRuntime, HostStats},
    store::{client_os, credential, default_device_name, loopback, normalize_os},
    tunnel::{AbortOnDrop, Failure, connect, probe, spawn_link_event_watcher},
    types::{Pairing, Tunnel},
};

const POLL_INTERVAL: Duration = Duration::from_secs(6);

impl Remote {
    pub(super) fn start_all_supervisors(&self, app: &AppHandle) {
        let mut state = self.state.lock().expect("remote state");
        state.local.generation += 1;
        if let Some(worker) = state.local.worker.take() {
            worker.abort();
        }
        state.local.status = "connecting";
        state.local.reason = None;
        let local_gen = state.local.generation;
        let app_clone = app.clone();
        state.local.worker = Some(tauri::async_runtime::spawn(async move {
            poll_local_loop(app_clone, local_gen).await;
        }));

        let saved_hosts = state.saved.hosts.clone();
        let mut old_hosts = std::mem::take(&mut state.hosts);
        let mut prev_gens = HashMap::with_capacity(old_hosts.len());
        for (id, mut rt) in old_hosts.drain() {
            prev_gens.insert(id, rt.generation);
            if let Some(worker) = rt.worker.take() {
                worker.abort();
            }
        }
        for host in saved_hosts {
            let host_id = host.id.clone();
            let generation = prev_gens.get(&host_id).copied().unwrap_or(0).saturating_add(1);
            let app_clone = app.clone();
            let pairing = host.pairing.clone();
            let worker = tauri::async_runtime::spawn(async move {
                supervise(app_clone, host_id, pairing, generation).await;
            });
            state
                .hosts
                .insert(host.id, HostRuntime::connecting(generation, Some(worker)));
        }
    }

    pub(super) fn spawn_host_supervisor(&self, app: &AppHandle, host_id: &str, pairing: Pairing) {
        let mut state = self.state.lock().expect("remote state");
        let next_gen = state
            .hosts
            .get(host_id)
            .map_or(1, |rt| rt.generation.saturating_add(1));
        if let Some(mut old) = state.hosts.remove(host_id)
            && let Some(worker) = old.worker.take()
        {
            worker.abort();
        }
        let app_clone = app.clone();
        let id = host_id.to_owned();
        let worker = tauri::async_runtime::spawn(async move {
            supervise(app_clone, id, pairing, next_gen).await;
        });
        state.hosts.insert(
            host_id.to_owned(),
            HostRuntime::connecting(next_gen, Some(worker)),
        );
    }
}

fn update_host_tunnel(
    app: &AppHandle,
    host_id: &str,
    generation: u64,
    tunnel: Tunnel,
    token: Option<String>,
) -> bool {
    let remote = app.state::<Remote>();
    let mut state = remote.state.lock().expect("remote state");
    let Some(rt) = state.hosts.get_mut(host_id) else {
        return false;
    };
    if rt.generation != generation {
        return false;
    }
    if tunnel.status != "connected" {
        rt.stats.rtt_ms = None;
        rt.stats.waiting_count = 0;
        rt.stats.running_count = 0;
    }
    rt.tunnel = tunnel;
    rt.token = token;
    true
}

fn update_host_tunnel_path(
    app: &AppHandle,
    host_id: &str,
    generation: u64,
    path: &'static str,
) -> bool {
    let remote = app.state::<Remote>();
    let mut state = remote.state.lock().expect("remote state");
    let Some(rt) = state.hosts.get_mut(host_id) else {
        return false;
    };
    if rt.generation != generation {
        return false;
    }
    if rt.tunnel.status == "connected" {
        rt.tunnel.path = Some(path);
    }
    true
}

async fn poll_local_loop(app: AppHandle, generation: u64) {
    let client = app.state::<Client>().inner().clone();
    #[cfg(feature = "bundled-hub")]
    {
        let _ = app
            .state::<crate::HubRelay>()
            .startup
            .ensure_running(&client)
            .await;
    }
    loop {
        let prev = {
            let remote = app.state::<Remote>();
            let state = remote.state.lock().expect("remote state");
            if state.local.generation != generation {
                return;
            }
            state.local.stats.clone()
        };
        let poll_result = match Hub::discover().await {
            Ok(hub) => poll_hub_stats(&client, &hub, &prev).await,
            Err(reason) => Err(PollError::Offline(reason)),
        };
        {
            let remote = app.state::<Remote>();
            let mut state = remote.state.lock().expect("remote state");
            if state.local.generation != generation {
                return;
            }
            match poll_result {
                Ok(stats) => {
                    state.local.status = "connected";
                    state.local.reason = None;
                    state.local.stats = HostStats {
                        os: stats.os.or_else(|| normalize_os(client_os())),
                        raw_host: stats.raw_host.or_else(|| Some(default_device_name())),
                        ..stats
                    };
                }
                Err(PollError::Offline(reason)) => {
                    state.local.status = "offline";
                    state.local.reason = Some(reason);
                    state.local.stats.rtt_ms = None;
                    state.local.stats.waiting_count = 0;
                    state.local.stats.running_count = 0;
                }
                Err(PollError::Unauthorized) => {
                    state.local.status = "offline";
                    state.local.reason = Some("本机鉴权失败".into());
                    state.local.stats.rtt_ms = None;
                    state.local.stats.waiting_count = 0;
                    state.local.stats.running_count = 0;
                }
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn poll_remote_loop(
    app: AppHandle,
    host_id: String,
    generation: u64,
    port: u16,
    token: String,
) {
    let client = app.state::<Client>().inner().clone();
    let hub = Hub {
        base: loopback(port),
        token,
        remote_host_id: Some(host_id.clone()),
        remote_generation: Some(generation),
    };
    loop {
        let prev = {
            let remote = app.state::<Remote>();
            let state = remote.state.lock().expect("remote state");
            let Some(rt) = state.hosts.get(&host_id) else {
                return;
            };
            if rt.generation != generation {
                return;
            }
            rt.stats.clone()
        };
        match poll_hub_stats(&client, &hub, &prev).await {
            Ok(stats) => {
                if !app
                    .state::<Remote>()
                    .apply_remote_poll_stats(&host_id, generation, stats)
                {
                    return;
                }
            }
            Err(PollError::Unauthorized) => {
                if app.state::<Remote>().handle_revoked(&host_id, generation) {
                    crate::desktop::refresh_tray(&app);
                }
                return;
            }
            Err(PollError::Offline(_)) => {}
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn supervise(app: AppHandle, host_id: String, pairing: Pairing, generation: u64) {
    let token = tauri::async_runtime::spawn_blocking({
        let id = pairing.device_id.clone();
        move || {
            credential(&id)?
                .get_password()
                .map_err(|err| err.to_string())
        }
    })
    .await
    .ok()
    .and_then(Result::ok);
    let Some(token) = token else {
        update_host_tunnel(
            &app,
            &host_id,
            generation,
            Tunnel::offline("无法读取系统凭据，请重新配对".into(), true),
            None,
        );
        return;
    };
    let client = app.state::<Client>().inner().clone();
    let mut delay = 1;
    loop {
        if !update_host_tunnel(&app, &host_id, generation, Tunnel::connecting(), None) {
            return;
        }
        let result = async {
            let (mut child, port, lines) = connect(&pairing, &token).await?;
            let (path_tx, path_rx) = tokio::sync::watch::channel(None::<&'static str>);
            let app_cb = app.clone();
            let host_id_cb = host_id.clone();
            let _link_events_guard = AbortOnDrop(Some(spawn_link_event_watcher(
                lines,
                Some(move |path| {
                    let _ = path_tx.send_replace(Some(path));
                    update_host_tunnel_path(&app_cb, &host_id_cb, generation, path)
                }),
            )));
            probe(&client, &mut child, port, &token).await?;
            delay = 1;
            let path = *path_rx.borrow();
            if !update_host_tunnel(
                &app,
                &host_id,
                generation,
                Tunnel {
                    status: "connected",
                    local_port: Some(port),
                    reason: None,
                    stopped: false,
                    path,
                },
                Some(token.clone()),
            ) {
                return Ok(());
            }
            let _poll_guard = AbortOnDrop(Some(tauri::async_runtime::spawn(poll_remote_loop(
                app.clone(),
                host_id.clone(),
                generation,
                port,
                token.clone(),
            ))));
            let exit = child.wait().await.map_err(|err| err.to_string())?;
            if exit.code() == Some(3) {
                Err(Failure::Revoked)
            } else {
                Err(Failure::Offline(format!("隧道已断开：{exit}")))
            }
        }
        .await;
        match result {
            Ok(()) => return,
            Err(Failure::Revoked) => {
                if app.state::<Remote>().handle_revoked(&host_id, generation) {
                    crate::desktop::refresh_tray(&app);
                }
                return;
            }
            Err(Failure::Offline(reason)) => {
                if !update_host_tunnel(
                    &app,
                    &host_id,
                    generation,
                    Tunnel::offline(reason, false),
                    None,
                ) {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}
