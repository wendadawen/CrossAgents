use reqwest::{Client, Url};
use tauri::{AppHandle, Manager, State, ipc::Channel};

use super::{
    Remote,
    pool::{PollError, extract_info_fields, post_self_device_name},
    store::{
        client_os, credential, delete_credential_bg, resolved_active_host_id, validate_client_name,
        validate_device_id, validate_direct_url, validate_pair_code, validate_token,
    },
    tunnel::{
        AbortOnDrop, connect_link, describe_failure, hidden, link_program, probe_link, probe_url,
        run_link_command, spawn_link_event_watcher,
    },
    types::{Connection, HubInfoPayload, IssuedPayload, Pairing, RedeemedPayload, Route, Target},
};

async fn persist_and_activate(
    app: &AppHandle,
    remote: &Remote,
    mut pairing: Pairing,
    token: String,
    info: HubInfoPayload,
) -> Result<Connection, String> {
    let (hub_id, _, live_host) = extract_info_fields(&info);
    if let Some(live_host) = live_host {
        pairing.target.host = live_host;
    }

    let cred_id = pairing.device_id.clone();
    let cred_token = token.clone();
    tauri::async_runtime::spawn_blocking(move || {
        credential(&cred_id)?
            .set_password(&cred_token)
            .map_err(|err| format!("无法安全保存设备凭据：{err}"))
    })
    .await
    .map_err(|err| err.to_string())??;

    let (host_id, _, replaced_device_ids) =
        remote.upsert_host_state(pairing.clone(), hub_id).await?;
    for old_device_id in replaced_device_ids {
        delete_credential_bg(old_device_id);
    }
    remote.spawn_host_supervisor(app, &host_id, pairing);
    crate::desktop::refresh_tray(app);
    Ok(remote.status())
}

pub(super) fn reject_self_link_pair(
    remote_hub_id: Option<&str>,
    local_hub_id: Option<&str>,
) -> Result<(), String> {
    let Some(remote_id) = remote_hub_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(local_id) = local_hub_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if remote_id.eq_ignore_ascii_case(local_id) {
        return Err("不能使用配对码配对当前本机，请直接使用「一键连接本机」。".into());
    }
    Ok(())
}

async fn commit_link_pair(
    app: &AppHandle,
    remote: &Remote,
    target: Target,
    route: Route,
    issued: IssuedPayload,
    steps: &Channel<String>,
) -> Result<Connection, String> {
    validate_device_id(&issued.device.id)?;
    let clean_name = validate_client_name(&issued.device.name)?;
    validate_token(&issued.token)?;
    let Route::Link { ref link } = route else {
        return Err("无效的配对路由".into());
    };
    let _ = steps.send("check".into());
    let (mut child, port, lines) = connect_link(link, &issued.token)
        .await
        .map_err(describe_failure)?;
    let _drain_guard = AbortOnDrop(Some(spawn_link_event_watcher(
        lines,
        None::<fn(&'static str) -> bool>,
    )));
    let info = probe_link(&app.state::<Client>(), &mut child, port, &issued.token)
        .await
        .map_err(describe_failure)?;
    drop(_drain_guard);
    drop(child);

    let local_hub_id =
        tauri::async_runtime::spawn_blocking(crate::local_hub_switch::local_machine_hub_id)
            .await
            .map_err(|err| err.to_string())?;
    reject_self_link_pair(info.hub_id.as_deref(), local_hub_id.as_deref())?;

    let pairing = Pairing {
        target,
        route,
        device_name: clean_name,
        device_id: issued.device.id,
        paired_at: time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|err| err.to_string())?,
    };
    persist_and_activate(app, remote, pairing, issued.token, info).await
}

pub(crate) async fn enroll_direct_host(
    app: &AppHandle,
    client: &Client,
    remote: &Remote,
    raw_url: String,
    issued: IssuedPayload,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let clean_url = validate_direct_url(&raw_url)?;
    validate_device_id(&issued.device.id)?;
    let clean_name = validate_client_name(&issued.device.name)?;
    validate_token(&issued.token)?;

    let parsed = Url::parse(&clean_url).map_err(|err| err.to_string())?;
    let info = probe_url(client, &parsed, &issued.token)
        .await
        .map_err(describe_failure)?;
    let fallback_host = parsed.host_str().unwrap_or("127.0.0.1").to_owned();
    let pairing = Pairing {
        target: Target {
            host: fallback_host,
        },
        route: Route::Direct { url: clean_url },
        device_name: clean_name,
        device_id: issued.device.id,
        paired_at: time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|err| err.to_string())?,
    };
    persist_and_activate(app, remote, pairing, issued.token, info).await
}

pub(crate) async fn reuse_direct_host(
    app: &AppHandle,
    remote: &Remote,
    host_id: &str,
    raw_url: String,
    info: HubInfoPayload,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let (hub_id, _, live_host) = extract_info_fields(&info);
    let (pairing, active_changed, route_changed, is_active) = remote
        .update_direct_host_state(host_id, &raw_url, hub_id, live_host, true)
        .await?;
    remote.apply_hub_info(host_id, &info).await;
    remote.spawn_host_supervisor(app, host_id, pairing);
    if !active_changed && (route_changed || is_active) {
        remote.notify_active_switch();
    }
    crate::desktop::refresh_tray(app);
    Ok(remote.status())
}

pub(crate) async fn refresh_local_direct_host(
    app: &AppHandle,
    remote: &Remote,
    hub_id: Option<&str>,
    raw_url: &str,
    previous_url: Option<&str>,
) {
    let _lock = remote.actions.lock().await;
    let found = remote
        .find_host_by_hub_id_or_direct_url(hub_id, raw_url)
        .or_else(|| {
            previous_url
                .filter(|prev| *prev != raw_url)
                .and_then(|prev| remote.find_host_by_hub_id_or_direct_url(None, prev))
        });
    let Some((host_id, _, _)) = found else {
        return;
    };
    let Ok((pairing, _, _, is_active)) = remote
        .update_direct_host_state(
            &host_id,
            raw_url,
            hub_id.map(str::to_owned),
            None,
            false,
        )
        .await
    else {
        return;
    };
    remote.spawn_host_supervisor(app, &host_id, pairing);
    if is_active {
        remote.notify_active_switch();
    }
    crate::desktop::refresh_tray(app);
}

#[tauri::command]
pub fn connection_get(remote: State<'_, Remote>) -> Connection {
    remote.status()
}

#[tauri::command]
pub fn connection_dismiss_revoked_notice(remote: State<'_, Remote>) -> Connection {
    remote.dismiss_revoked_notice();
    remote.status()
}

#[tauri::command]
pub async fn connection_set_client_name(
    app: AppHandle,
    client: State<'_, Client>,
    remote: State<'_, Remote>,
    name: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let (clean_name, hubs) = remote.set_client_name_state(&name).await?;
    let mut tray_dirty = false;
    for hub in hubs {
        match post_self_device_name(&client, &hub, &clean_name).await {
            Ok(device) => {
                remote.sync_device_meta(&hub.host_id, &device.name).await;
            }
            Err(PollError::Unauthorized) => {
                if remote.unauthorized(&hub).await {
                    tray_dirty = true;
                }
            }
            Err(PollError::Offline(_)) => {}
        }
    }
    if tray_dirty {
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_pair_code(
    app: AppHandle,
    remote: State<'_, Remote>,
    code: String,
    device_name: Option<String>,
    steps: Channel<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let effective_name = match device_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(explicit) => validate_client_name(explicit)?,
        None => remote.client_name(),
    };
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    validate_pair_code(&code)?;
    let _ = steps.send("redeem".into());
    let mut command = hidden(link_program()?);
    command.args(["redeem", "--name", &effective_name, "--os", client_os()]);
    let reply = run_link_command(command, Some(&code)).await?;
    let reply: RedeemedPayload =
        serde_json::from_str(&reply).map_err(|_| "配对响应无效".to_owned())?;
    let target = Target {
        host: reply.host.chars().take(120).collect(),
    };
    let _ = steps.send("forward".into());
    commit_link_pair(
        &app,
        &remote,
        target,
        Route::Link { link: reply.link },
        reply.issued,
        &steps,
    )
    .await
}

#[tauri::command]
pub async fn connection_switch_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    if remote.switch_host_state(&host_id).await? {
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_rename_host(
    app: AppHandle,
    client: State<'_, Client>,
    remote: State<'_, Remote>,
    host_id: String,
    name: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    remote.rename_host_against_hub(&client, &host_id, &name).await?;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_reconnect_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let host = remote.resolve_reconnect_target(&host_id)?;
    remote.spawn_host_supervisor(&app, &host.id, host.pairing);
    let is_active = {
        let state = crate::lock_unpoisoned(&remote.state);
        resolved_active_host_id(&state.saved) == host.id
    };
    if is_active {
        remote.notify_active_switch();
    }
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_forget_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let (removed, _) = remote.forget_host_state(&host_id).await?;
    let _ = tauri::async_runtime::spawn_blocking(move || {
        credential(&removed.pairing.device_id)
            .and_then(|entry| entry.delete_credential().map_err(|err| err.to_string()))
    })
    .await;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}
