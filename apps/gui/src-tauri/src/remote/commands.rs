use reqwest::Client;
use tauri::{AppHandle, Manager, State, ipc::Channel};

use crate::Hub;

use super::{
    Remote,
    store::{
        client_os, credential, delete_credential_bg, device_name, resolved_active_host_id,
        validate_pair_code, validate_token,
    },
    tunnel::{
        AbortOnDrop, connect, describe_failure, hidden, link_program, probe, run_link_command,
        spawn_link_event_watcher,
    },
    types::{
        Connection, IssuedPayload, LOCAL_HOST_ID, Pairing, RedeemedPayload, Route, Target,
    },
};

async fn commit_pair(
    app: &AppHandle,
    remote: &Remote,
    target: Target,
    route: Route,
    issued: IssuedPayload,
    steps: &Channel<String>,
) -> Result<Connection, String> {
    device_name(&issued.device.id)?;
    device_name(&issued.device.name)?;
    validate_token(&issued.token)?;
    let pairing = Pairing {
        target,
        route,
        device_name: issued.device.name,
        device_id: issued.device.id,
        paired_at: time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|err| err.to_string())?,
    };
    let _ = steps.send("check".into());
    store_pairing(app, remote, pairing, issued.token).await
}

async fn store_pairing(
    app: &AppHandle,
    remote: &Remote,
    pairing: Pairing,
    token: String,
) -> Result<Connection, String> {
    let (mut child, port, lines) = connect(&pairing, &token).await.map_err(describe_failure)?;
    let _drain_guard = AbortOnDrop(Some(spawn_link_event_watcher(
        lines,
        None::<fn(&'static str) -> bool>,
    )));
    probe(&app.state::<Client>(), &mut child, port, &token)
        .await
        .map_err(describe_failure)?;
    drop(_drain_guard);
    drop(child);

    let cred_id = pairing.device_id.clone();
    let cred_token = token.clone();
    tauri::async_runtime::spawn_blocking(move || {
        credential(&cred_id)?
            .set_password(&cred_token)
            .map_err(|err| format!("无法安全保存设备凭据：{err}"))
    })
    .await
    .map_err(|err| err.to_string())??;

    let (host_id, _, replaced_device_ids) = remote.upsert_host_state(pairing.clone())?;
    for old_device_id in replaced_device_ids {
        delete_credential_bg(old_device_id);
    }
    remote.spawn_host_supervisor(app, &host_id, pairing);
    crate::desktop::refresh_tray(app);
    Ok(remote.status())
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
pub async fn connection_pair_code(
    app: AppHandle,
    remote: State<'_, Remote>,
    code: String,
    device_name: String,
    steps: Channel<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    self::device_name(&device_name)?;
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    validate_pair_code(&code)?;
    let _ = steps.send("redeem".into());
    let mut command = hidden(link_program()?);
    command.args(["redeem", "--name", &device_name, "--os", client_os()]);
    let reply = run_link_command(command, Some(&code)).await?;
    let reply: RedeemedPayload =
        serde_json::from_str(&reply).map_err(|_| "配对响应无效".to_owned())?;
    let target = Target {
        host: reply.host.chars().take(120).collect(),
    };
    let _ = steps.send("forward".into());
    commit_pair(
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
    if remote.switch_host_state(&host_id)? {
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
    alias: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let hub = if host_id == LOCAL_HOST_ID {
        Hub::discover().await.ok()
    } else {
        remote.connected_remote_hub(&host_id)?
    };
    remote
        .rename_host_against_hub(&client, &host_id, hub, &alias)
        .await?;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_reconnect_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: Option<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    if let Some(host) = remote.resolve_reconnect_target(host_id.as_deref())? {
        remote.spawn_host_supervisor(&app, &host.id, host.pairing);
        let is_active = {
            let state = remote.state.lock().expect("remote state");
            resolved_active_host_id(&state.saved) == host.id
        };
        if is_active {
            remote.notify_active_switch();
        }
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_forget_host(
    app: AppHandle,
    remote: State<'_, Remote>,
    host_id: Option<String>,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let Some(target_id) = remote.resolve_forget_target(host_id.as_deref())? else {
        return Ok(remote.status());
    };
    let (removed, _) = remote.forget_host_state(&target_id)?;
    let _ = tauri::async_runtime::spawn_blocking(move || {
        credential(&removed.pairing.device_id)
            .and_then(|entry| entry.delete_credential().map_err(|err| err.to_string()))
    })
    .await;
    crate::desktop::refresh_tray(&app);
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_use(
    app: AppHandle,
    remote: State<'_, Remote>,
    mode: String,
) -> Result<Connection, String> {
    let _lock = remote.actions.lock().await;
    let target_id = match mode.as_str() {
        "local" => LOCAL_HOST_ID.to_owned(),
        "remote" => {
            let state = remote.state.lock().expect("remote state");
            let current = resolved_active_host_id(&state.saved);
            if current != LOCAL_HOST_ID {
                current.to_owned()
            } else {
                state
                    .saved
                    .hosts
                    .first()
                    .map(|h| h.id.clone())
                    .ok_or_else(|| "还没有与远程主机配对".to_owned())?
            }
        }
        _ => return Err("连接模式无效".into()),
    };
    if remote.switch_host_state(&target_id)? {
        crate::desktop::refresh_tray(&app);
    }
    Ok(remote.status())
}

#[tauri::command]
pub async fn connection_reconnect(
    app: AppHandle,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    connection_reconnect_host(app, remote, None).await
}

#[tauri::command]
pub async fn connection_forget(
    app: AppHandle,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    connection_forget_host(app, remote, None).await
}
