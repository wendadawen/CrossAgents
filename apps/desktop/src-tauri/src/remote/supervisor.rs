use std::{collections::HashMap, time::Duration};

use reqwest::{Client, Url};
use tauri::{AppHandle, Manager};

use crate::Hub;

use super::{
    Remote,
    pool::{PollError, poll_hub_stats, post_self_device_name, stats_from_info},
    state::HostRuntime,
    store::{credential, loopback},
    tunnel::{
        AbortOnDrop, Failure, connect_link, probe_link, probe_url, spawn_link_event_watcher,
    },
    types::{Link, Pairing, Route, Tunnel},
};

const POLL_INTERVAL: Duration = Duration::from_secs(6);

impl Remote {
    pub(super) fn start_all_supervisors(&self, app: &AppHandle) {
        let mut state = crate::lock_unpoisoned(&self.state);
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
            let generation = prev_gens
                .get(&host_id)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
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
        let mut state = crate::lock_unpoisoned(&self.state);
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
    let mut state = crate::lock_unpoisoned(&remote.state);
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
    let mut state = crate::lock_unpoisoned(&remote.state);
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

async fn sync_client_name_if_needed(app: &AppHandle, client: &Client, hub: &Hub) {
    let remote = app.state::<Remote>();
    let desired = {
        let state = crate::lock_unpoisoned(&remote.state);
        let current = state
            .saved
            .hosts
            .iter()
            .find(|h| h.id == hub.host_id)
            .map(|h| h.pairing.device_name.as_str());
        if current != Some(state.saved.client_name.as_str()) {
            Some(state.saved.client_name.clone())
        } else {
            None
        }
    };
    let Some(name) = desired else {
        return;
    };
    match post_self_device_name(client, hub, &name).await {
        Ok(device) => {
            remote.sync_device_meta(&hub.host_id, &device.name).await;
        }
        Err(PollError::Unauthorized) => {
            if remote.unauthorized(hub).await {
                crate::desktop::refresh_tray(app);
            }
        }
        Err(PollError::Offline(_)) => {}
    }
}

async fn poll_host_loop(
    app: AppHandle,
    host_id: String,
    device_id: String,
    generation: u64,
    base: Url,
    token: String,
    break_on_offline: bool,
) -> Result<(), Failure> {
    let client = app.state::<Client>().inner().clone();
    let hub = Hub {
        base,
        token,
        host_id: host_id.clone(),
        device_id,
        generation,
    };
    sync_client_name_if_needed(&app, &client, &hub).await;
    loop {
        let prev = {
            let remote = app.state::<Remote>();
            let state = crate::lock_unpoisoned(&remote.state);
            let Some(rt) = state.hosts.get(&host_id) else {
                return Ok(());
            };
            if rt.generation != generation {
                return Ok(());
            }
            rt.stats.clone()
        };
        match poll_hub_stats(&client, &hub, &prev).await {
            Ok(stats) => {
                if !app
                    .state::<Remote>()
                    .apply_poll_stats(&host_id, generation, stats)
                    .await
                {
                    return Ok(());
                }
            }
            Err(PollError::Unauthorized) => return Err(Failure::Revoked),
            Err(PollError::Offline(reason)) => {
                if break_on_offline {
                    return Err(Failure::Offline(reason));
                }
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn supervise_link_once(
    app: &AppHandle,
    client: &Client,
    host_id: &str,
    device_id: &str,
    link: &Link,
    token: &str,
    generation: u64,
) -> Result<(), Failure> {
    let (mut child, port, lines) = connect_link(link, token).await?;
    let (path_tx, path_rx) = tokio::sync::watch::channel(None::<&'static str>);
    let app_cb = app.clone();
    let host_id_cb = host_id.to_owned();
    let _link_events_guard = AbortOnDrop(Some(spawn_link_event_watcher(
        lines,
        Some(move |path| {
            let _ = path_tx.send_replace(Some(path));
            update_host_tunnel_path(&app_cb, &host_id_cb, generation, path)
        }),
    )));
    let info = probe_link(client, &mut child, port, token).await?;
    let path = *path_rx.borrow();
    let base = loopback(port).map_err(Failure::Offline)?;
    if !update_host_tunnel(
        app,
        host_id,
        generation,
        Tunnel {
            status: "connected",
            base_url: Some(base.clone()),
            reason: None,
            stopped: false,
            path,
        },
        Some(token.to_owned()),
    ) {
        return Ok(());
    }
    let remote = app.state::<Remote>();
    remote.apply_hub_info(host_id, &info).await;
    let initial_stats = stats_from_info(&info, &Default::default(), None);
    remote.apply_poll_stats(host_id, generation, initial_stats).await;
    crate::desktop::refresh_tray(app);

    let app_poll = app.clone();
    let host_poll = host_id.to_owned();
    let dev_poll = device_id.to_owned();
    let tok_poll = token.to_owned();
    let _poll_guard = AbortOnDrop(Some(tauri::async_runtime::spawn(async move {
        if let Err(Failure::Revoked) =
            poll_host_loop(app_poll.clone(), host_poll.clone(), dev_poll, generation, base, tok_poll, false)
                .await
            && app_poll
                .state::<Remote>()
                .handle_revoked(&host_poll, generation)
                .await
        {
            crate::desktop::refresh_tray(&app_poll);
        }
    })));
    let exit = child.wait().await.map_err(|err| err.to_string())?;
    if exit.code() == Some(3) {
        Err(Failure::Revoked)
    } else {
        Err(Failure::Offline(format!("隧道已断开：{exit}")))
    }
}

async fn supervise_direct_once(
    app: &AppHandle,
    client: &Client,
    host_id: &str,
    device_id: &str,
    raw_url: &str,
    token: &str,
    generation: u64,
) -> Result<(), Failure> {
    let base = Url::parse(raw_url).map_err(|err| Failure::Offline(err.to_string()))?;
    let info = probe_url(client, &base, token).await?;
    if !update_host_tunnel(
        app,
        host_id,
        generation,
        Tunnel {
            status: "connected",
            base_url: Some(base.clone()),
            reason: None,
            stopped: false,
            path: Some("direct"),
        },
        Some(token.to_owned()),
    ) {
        return Ok(());
    }
    let remote = app.state::<Remote>();
    remote.apply_hub_info(host_id, &info).await;
    let initial_stats = stats_from_info(&info, &Default::default(), None);
    remote.apply_poll_stats(host_id, generation, initial_stats).await;
    crate::desktop::refresh_tray(app);

    poll_host_loop(
        app.clone(),
        host_id.to_owned(),
        device_id.to_owned(),
        generation,
        base,
        token.to_owned(),
        true,
    )
    .await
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
        let result = match &pairing.route {
            Route::Link { link } => {
                supervise_link_once(
                    &app,
                    &client,
                    &host_id,
                    &pairing.device_id,
                    link,
                    &token,
                    generation,
                )
                .await
            }
            Route::Direct { url } => {
                supervise_direct_once(
                    &app,
                    &client,
                    &host_id,
                    &pairing.device_id,
                    url,
                    &token,
                    generation,
                )
                .await
            }
        };
        match result {
            Ok(()) => return,
            Err(Failure::Revoked) => {
                if app.state::<Remote>().handle_revoked(&host_id, generation).await {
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
                crate::desktop::refresh_tray(&app);
            }
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}
