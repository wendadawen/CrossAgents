use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::OnceLock,
    time::Duration,
};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::remote::{
    Connection, HubInfoPayload, IssuedPayload, Remote, client_headers, client_os, credential,
    enroll_direct_host, refresh_local_direct_host, reuse_direct_host,
};

const STALE_DEVICE_OFFLINE_SECS: i64 = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHubStatus {
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundled_version: Option<String>,
    pub update_available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct HubFile {
    port: u16,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalHubMeta {
    port: u16,
    version: Option<String>,
    token: Option<String>,
}

#[derive(Serialize)]
struct IssueLocalDeviceRequest<'a> {
    name: &'a str,
    kind: &'static str,
    level: &'static str,
    os: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct HubDeviceRecord {
    id: String,
    name: String,
    os: Option<String>,
    last_seen_at: Option<String>,
    revoked_at: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListDevicesPayload {
    devices: Vec<HubDeviceRecord>,
}

fn trimmed_non_empty(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn hub_home() -> Result<PathBuf, String> {
    std::env::var_os("CROSSAGENTS_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".crossagents")))
        .ok_or_else(|| "无法确定 CrossAgents 数据目录".into())
}

fn hub_executable() -> &'static str {
    if cfg!(windows) { "crossagents.exe" } else { "crossagents" }
}

fn bundled_executable() -> Option<PathBuf> {
    #[cfg(feature = "bundled-hub")]
    {
        let path = std::env::current_exe().ok()?.with_file_name(hub_executable());
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn path_executable() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(hub_executable()))
        .find(|candidate| candidate.is_file())
}

enum HubBinary {
    #[cfg(feature = "bundled-hub")]
    Bundled(PathBuf),
    Path(PathBuf),
}

fn locate_hub_binary() -> Option<HubBinary> {
    #[cfg(feature = "bundled-hub")]
    if let Some(exe) = bundled_executable() {
        return Some(HubBinary::Bundled(exe));
    }
    let _ = bundled_executable();
    path_executable().map(HubBinary::Path)
}

fn run_cli(exe: &Path, args: &[&str], home: Option<&Path>) -> std::io::Result<Output> {
    let mut command = Command::new(exe);
    command.args(args).stdin(Stdio::null());
    if let Some(home) = home {
        command.env("CROSSAGENTS_HOME", home);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.output()
}

fn format_cli_failure_parts(action: &str, stderr: &[u8], stdout: &[u8], code: Option<i32>) -> String {
    let err = String::from_utf8_lossy(stderr).trim().to_owned();
    if !err.is_empty() {
        return err;
    }
    let out = String::from_utf8_lossy(stdout).trim().to_owned();
    if !out.is_empty() {
        return out;
    }
    match code {
        Some(code) => format!("{action}失败（退出码 {code}）"),
        None => format!("{action}失败（进程异常终止）"),
    }
}

fn format_cli_failure(action: &str, output: &Output) -> String {
    format_cli_failure_parts(action, &output.stderr, &output.stdout, output.status.code())
}

fn parse_cli_version(stdout: &str) -> Option<String> {
    stdout
        .trim()
        .strip_prefix("crossagents ")
        .filter(|v| {
            v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
                && v.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
        .map(str::to_owned)
}

fn version_of(exe: &Path) -> std::io::Result<Option<String>> {
    let output = run_cli(exe, &["--version"], None)?;
    Ok(output.status.success().then(|| parse_cli_version(&String::from_utf8_lossy(&output.stdout))).flatten())
}

fn bundled_version() -> Option<String> {
    static CACHED: OnceLock<Option<String>> = OnceLock::new();
    CACHED.get_or_init(|| version_of(&bundled_executable()?).ok().flatten()).clone()
}

fn is_older_version(running: &str, bundled: &str) -> bool {
    matches!((Version::parse(running.trim()), Version::parse(bundled.trim())), (Ok(a), Ok(b)) if a < b)
}

fn is_update_available(running: Option<&str>, bundled: Option<&str>) -> bool {
    matches!((running, bundled), (Some(run), Some(ship)) if is_older_version(run, ship))
}

/// Best-effort cleanup of older `<home>/bin/<ver>` and `<home>/shims/<ver>` directories after
/// the current Hub version is up. Only valid semver directories different from `keep` are removed.
fn prune_old_versions(parent: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && entry.file_name().to_str().is_some_and(|n| n != keep && Version::parse(n).is_ok())
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(feature = "bundled-hub")]
fn prepare_bundled_binary(shipped: &Path, home: &Path) -> std::io::Result<(PathBuf, String)> {
    let version = version_of(shipped)?.ok_or_else(|| std::io::Error::other("invalid bundled crossagents version"))?;
    let dir = home.join("bin").join(&version);
    let target = dir.join(hub_executable());
    if target.is_file() {
        return Ok((target, version));
    }
    fs::create_dir_all(&dir)?;
    let partial = tempfile::NamedTempFile::new_in(&dir)?;
    fs::copy(shipped, partial.path())?;
    match partial.persist_noclobber(&target) {
        Ok(_) => Ok((target, version)),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists && target.is_file() => Ok((target, version)),
        Err(err) => Err(err.error),
    }
}

fn resolve_runnable_binary(
    #[cfg_attr(not(feature = "bundled-hub"), allow(unused_variables))] home: &Path,
) -> Result<(PathBuf, Option<String>), String> {
    match locate_hub_binary() {
        #[cfg(feature = "bundled-hub")]
        Some(HubBinary::Bundled(shipped)) => prepare_bundled_binary(&shipped, home)
            .map(|(exe, ver)| (exe, Some(ver)))
            .map_err(|err| format!("无法准备本机 crossagents 程序：{err}")),
        Some(HubBinary::Path(exe)) => Ok((exe, None)),
        None => Err("未找到本机 crossagents 程序，请先安装或使用完整安装包".into()),
    }
}

fn parse_hub_file(bytes: &[u8]) -> Option<HubFile> {
    let mut hub: HubFile = serde_json::from_slice(bytes).ok()?;
    hub.version = trimmed_non_empty(hub.version.as_deref());
    Some(hub)
}

fn read_local_hub_meta(home: &Path) -> Option<LocalHubMeta> {
    let hub = parse_hub_file(&fs::read(home.join("hub.json")).ok()?)?;
    let token = trimmed_non_empty(fs::read_to_string(home.join("token")).ok().as_deref());
    Some(LocalHubMeta { port: hub.port, version: hub.version, token })
}

fn offline_status(installed: bool, bundled_version: Option<String>) -> LocalHubStatus {
    LocalHubStatus {
        installed, running: false, url: None, hub_id: None, hostname: None,
        running_version: None, bundled_version, update_available: false,
    }
}

fn running_status(
    installed: bool,
    url: String,
    info: Option<HubInfoPayload>,
    file_version: Option<String>,
    bundled_version: Option<String>,
) -> LocalHubStatus {
    let running_version = info.as_ref().and_then(|i| trimmed_non_empty(i.version.as_deref())).or(file_version);
    let update_available = is_update_available(running_version.as_deref(), bundled_version.as_deref());
    LocalHubStatus {
        installed,
        running: true,
        url: Some(url),
        hub_id: info.as_ref().and_then(|i| trimmed_non_empty(i.hub_id.as_deref())),
        hostname: info.as_ref().and_then(|i| i.machine.as_ref()).and_then(|m| trimmed_non_empty(m.hostname.as_deref())),
        running_version,
        bundled_version,
        update_available,
    }
}

async fn probe_local_hub_detailed(client: &Client) -> (LocalHubStatus, Option<String>) {
    let (installed, bundled, probe_meta) = tauri::async_runtime::spawn_blocking(|| {
        let installed = locate_hub_binary().is_some();
        let bundled = bundled_version();
        let meta = hub_home().and_then(|home| {
            read_local_hub_meta(&home).ok_or_else(|| "未找到有效的 hub.json".to_owned())
        });
        (installed, bundled, meta)
    })
    .await
    .unwrap_or_else(|err| (false, None, Err(err.to_string())));

    let meta = match probe_meta {
        Ok(meta) => meta,
        Err(reason) => return (offline_status(installed, bundled), Some(reason)),
    };

    let url = format!("http://127.0.0.1:{}", meta.port);
    let has_token = meta.token.is_some();
    let endpoint = format!("{url}{}", if has_token { "/v1/info" } else { "/v1/health" });
    let mut req = client.get(endpoint.as_str()).timeout(Duration::from_secs(2));
    if let Some(token) = meta.token {
        req = req.bearer_auth(token);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            let info = if has_token { resp.json::<HubInfoPayload>().await.ok() } else { None };
            (running_status(installed, url, info, meta.version, bundled), None)
        }
        Ok(resp) => (offline_status(installed, bundled), Some(format!("{endpoint} 返回 HTTP {}", resp.status()))),
        Err(err) => (offline_status(installed, bundled), Some(format!("连接 {endpoint} 失败：{}", err.without_url()))),
    }
}

async fn probe_local_hub(client: &Client) -> LocalHubStatus {
    probe_local_hub_detailed(client).await.0
}

async fn ensure_local_hub_started(client: &Client) -> Result<LocalHubStatus, String> {
    let status = probe_local_hub(client).await;
    if status.running {
        return Ok(status);
    }

    // `crossagents hub start` detaches `hub run` internally, waits up to 30s for readiness,
    // and prints the exact failure reason from `hub.log` to stderr.
    tauri::async_runtime::spawn_blocking(|| -> Result<(), String> {
        let home = hub_home()?;
        let (exe, installed_version) = resolve_runnable_binary(&home)?;
        let output = run_cli(&exe, &["hub", "start"], Some(&home))
            .map_err(|err| format!("无法启动本机 Hub：{err}"))?;
        if !output.status.success() {
            return Err(format_cli_failure("启动本机 Hub", &output));
        }
        if let Some(version) = installed_version.or_else(|| version_of(&exe).ok().flatten()) {
            prune_old_versions(&home.join("bin"), &version);
            prune_old_versions(&home.join("shims"), &version);
        }
        Ok(())
    })
    .await
    .map_err(|err| err.to_string())??;

    let mut last_reason = None;
    for attempt in 0..20 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let (next, reason) = probe_local_hub_detailed(client).await;
        if next.running {
            return Ok(next);
        }
        last_reason = reason;
    }
    match last_reason {
        Some(reason) => Err(format!("本机 Hub 启动后无法访问：{reason}")),
        None => Err("本机 Hub 启动后未响应，请检查日志".into()),
    }
}

async fn restart_local_hub_service(client: &Client) -> Result<LocalHubStatus, String> {
    let stop_error = tauri::async_runtime::spawn_blocking(|| -> Result<Option<String>, String> {
        let home = hub_home()?;
        let (exe, _) = resolve_runnable_binary(&home)?;
        Ok(match run_cli(&exe, &["hub", "stop"], Some(&home)) {
            Ok(output) if output.status.success() => None,
            Ok(output) => Some(format_cli_failure("停止本机 Hub", &output)),
            Err(err) => Some(format!("无法执行停止本机 Hub 命令：{err}")),
        })
    })
    .await
    .map_err(|err| err.to_string())??;

    let mut still_running = false;
    for attempt in 0..10 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        still_running = probe_local_hub(client).await.running;
        if !still_running {
            break;
        }
    }
    if still_running {
        return Err(match stop_error {
            Some(err) => format!("停止旧版 Hub 失败：{err}"),
            None => "旧版 Hub 仍在运行，无法完成重启升级".into(),
        });
    }
    ensure_local_hub_started(client).await
}

fn normalize_device_os(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" | "mac" => Some("macos"),
        "windows" | "win32" | "win" => Some("windows"),
        "linux" => Some("linux"),
        "ios" | "iphoneos" => Some("ios"),
        "android" => Some("android"),
        _ => None,
    }
}

fn is_device_offline(last_seen_at: Option<&str>, now: time::OffsetDateTime) -> bool {
    let Some(raw) = last_seen_at.map(str::trim).filter(|s| !s.is_empty()) else { return true };
    let Ok(seen) = time::OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339) else {
        return false;
    };
    (now - seen) > time::Duration::seconds(STALE_DEVICE_OFFLINE_SECS)
}

fn find_colliding_device<'a>(devices: &'a [HubDeviceRecord], client_name: &str) -> Option<&'a HubDeviceRecord> {
    let wanted = client_name.trim().to_lowercase();
    devices.iter().find(|d| d.revoked_at.is_none() && d.name.trim().to_lowercase() == wanted)
}

fn should_replace_colliding_device(
    device: &HubDeviceRecord,
    my_os: &str,
    stale_device_id: Option<&str>,
    now: time::OffsetDateTime,
) -> bool {
    if device.revoked_at.is_some() {
        return false;
    }
    if stale_device_id.is_some_and(|stale| stale == device.id) {
        return true;
    }
    let same_os = normalize_device_os(device.os.as_deref())
        .zip(normalize_device_os(Some(my_os)))
        .is_some_and(|(a, b)| a == b);
    same_os && is_device_offline(device.last_seen_at.as_deref(), now)
}

fn conflict_active_device_error(client_name: &str) -> String {
    format!("本机已存在同名在线客户端「{client_name}」，请修改客户端名称或在「我的Hub」中先移除旧设备")
}

fn local_hub_request(client: &Client, method: Method, url: String, token: &str, timeout_secs: u64) -> RequestBuilder {
    client_headers(client.request(method, url).bearer_auth(token).timeout(Duration::from_secs(timeout_secs)))
}

async fn probe_device_token(client: &Client, url: &str, token: &str) -> Result<Option<HubInfoPayload>, String> {
    let response = local_hub_request(client, Method::GET, format!("{url}/v1/info"), token, 3)
        .send()
        .await
        .map_err(|err| format!("无法验证本机客户端凭据：{}", err.without_url()))?;
    match response.status() {
        StatusCode::OK => response.json::<HubInfoPayload>().await.map(Some).map_err(|_| "本机 Hub 返回了无效的主机信息".to_owned()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(None),
        status => Err(format!("验证本机客户端凭据失败（HTTP {status}）")),
    }
}

async fn revoke_local_device(client: &Client, url: &str, master_token: &str, device_id: &str) -> Result<(), String> {
    let encoded_id = utf8_percent_encode(device_id, NON_ALPHANUMERIC);
    let response = local_hub_request(client, Method::DELETE, format!("{url}/v1/devices/{encoded_id}"), master_token, 5)
        .send()
        .await
        .map_err(|err| format!("无法清理本机旧设备记录：{}", err.without_url()))?;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_FOUND {
        Ok(())
    } else {
        Err(format!("清理本机旧设备记录失败（HTTP {status}）"))
    }
}

async fn issue_local_device(client: &Client, url: &str, master_token: &str, client_name: &str) -> Result<reqwest::Response, String> {
    local_hub_request(client, Method::POST, format!("{url}/v1/devices"), master_token, 5)
        .json(&IssueLocalDeviceRequest { name: client_name, kind: "client", level: "admin", os: client_os() })
        .send()
        .await
        .map_err(|err| format!("无法向本机 Hub 签发客户端凭据：{}", err.without_url()))
}

async fn recover_conflict_and_reissue(
    client: &Client,
    url: &str,
    master_token: &str,
    client_name: &str,
    stale_device_id: Option<&str>,
) -> Result<reqwest::Response, String> {
    let list_resp = local_hub_request(client, Method::GET, format!("{url}/v1/devices"), master_token, 5)
        .send()
        .await
        .map_err(|err| format!("无法读取本机设备列表：{}", err.without_url()))?;
    let active_err = || conflict_active_device_error(client_name);
    if !list_resp.status().is_success() {
        return Err(active_err());
    }
    let payload = list_resp.json::<ListDevicesPayload>().await.map_err(|_| active_err())?;
    let colliding = find_colliding_device(&payload.devices, client_name).ok_or_else(&active_err)?;
    if !should_replace_colliding_device(colliding, client_os(), stale_device_id, time::OffsetDateTime::now_utc()) {
        return Err(active_err());
    }
    revoke_local_device(client, url, master_token, &colliding.id).await?;
    let retry = issue_local_device(client, url, master_token, client_name).await?;
    if retry.status() == StatusCode::CONFLICT {
        return Err(active_err());
    }
    Ok(retry)
}

#[tauri::command]
pub async fn local_hub_status(client: State<'_, Client>) -> Result<LocalHubStatus, String> {
    Ok(probe_local_hub(&client).await)
}

#[tauri::command]
pub async fn local_hub_start(client: State<'_, Client>) -> Result<LocalHubStatus, String> {
    ensure_local_hub_started(&client).await
}

#[tauri::command]
pub async fn local_hub_stop(client: State<'_, Client>) -> Result<LocalHubStatus, String> {
    tauri::async_runtime::spawn_blocking(|| -> Result<(), String> {
        let home = hub_home()?;
        let (exe, _) = resolve_runnable_binary(&home)?;
        let output = run_cli(&exe, &["hub", "stop"], Some(&home))
            .map_err(|err| format!("停止本机 Hub 失败：{err}"))?;
        if output.status.success() { Ok(()) } else { Err(format_cli_failure("停止本机 Hub", &output)) }
    })
    .await
    .map_err(|err| err.to_string())??;
    Ok(probe_local_hub(&client).await)
}

#[tauri::command]
pub async fn local_hub_restart(
    app: AppHandle,
    client: State<'_, Client>,
    remote: State<'_, Remote>,
) -> Result<LocalHubStatus, String> {
    let previous_url = probe_local_hub(&client).await.url;
    let status = restart_local_hub_service(&client).await?;
    if let Some(url) = status.url.as_deref() {
        refresh_local_direct_host(&app, &remote, status.hub_id.as_deref(), url, previous_url.as_deref()).await;
    }
    Ok(status)
}

#[tauri::command]
pub async fn local_hub_connect(
    app: AppHandle,
    client: State<'_, Client>,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    let mut status = ensure_local_hub_started(&client).await?;
    let previous_url = status.url.clone();
    if status.update_available {
        status = restart_local_hub_service(&client).await?;
    }
    let (port, master_token) = tauri::async_runtime::spawn_blocking(|| -> Result<(u16, String), String> {
        let meta = read_local_hub_meta(&hub_home()?)
            .ok_or_else(|| "无法读取本机 Hub 端口或凭据文件".to_owned())?;
        Ok((meta.port, meta.token.ok_or_else(|| "无法读取本机 Hub 凭据文件".to_owned())?))
    })
    .await
    .map_err(|err| err.to_string())??;

    let url = status.url.unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
    let existing = remote
        .find_host_by_hub_id_or_direct_url(status.hub_id.as_deref(), &url)
        .or_else(|| {
            previous_url
                .as_deref()
                .filter(|prev| *prev != url.as_str())
                .and_then(|prev| remote.find_host_by_hub_id_or_direct_url(None, prev))
        });

    let mut stale_device_id: Option<String> = None;
    if let Some((host_id, device_id, _saved_route_url)) = existing {
        let id = device_id.clone();
        let saved_token = tauri::async_runtime::spawn_blocking(move || {
            credential(&id).ok().and_then(|e| e.get_password().ok()).filter(|t| !t.trim().is_empty())
        })
        .await
        .ok()
        .flatten();
        if let Some(token) = saved_token
            && let Some(info) = probe_device_token(&client, &url, &token).await?
        {
            return reuse_direct_host(&app, &remote, &host_id, url, info).await;
        }
        stale_device_id = Some(device_id);
    }

    if let Some(ref stale_id) = stale_device_id {
        let _ = revoke_local_device(&client, &url, &master_token, stale_id).await;
    }

    let client_name = remote.client_name();
    let response = issue_local_device(&client, &url, &master_token, &client_name).await?;
    let response = if response.status() == StatusCode::CONFLICT {
        recover_conflict_and_reissue(&client, &url, &master_token, &client_name, stale_device_id.as_deref()).await?
    } else {
        response
    };
    if !response.status().is_success() {
        return Err(format!("本机 Hub 签发客户端凭据失败（HTTP {}）", response.status()));
    }
    let issued = response
        .json::<IssuedPayload>()
        .await
        .map_err(|_| "本机 Hub 返回了无效的凭据响应".to_owned())?;
    enroll_direct_host(&app, &client, &remote, url, issued).await
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        extract::{Path as AxumPath, State as AxumState},
        http::{HeaderMap, StatusCode as AxumStatusCode},
        routing::{delete, get},
    };
    use serde_json::{Value, json};

    use super::*;

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tauri::async_runtime::block_on(future)
    }

    fn test_client() -> Client {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Client::builder().no_proxy().build().expect("test client")
    }

    fn device(id: &str, name: &str, os: Option<&str>, last_seen_at: Option<&str>) -> HubDeviceRecord {
        HubDeviceRecord {
            id: id.to_owned(),
            name: name.to_owned(),
            os: os.map(str::to_owned),
            last_seen_at: last_seen_at.map(str::to_owned),
            revoked_at: None,
        }
    }

    #[test]
    fn parses_hub_json_with_and_without_version() {
        assert_eq!(
            parse_hub_file(br#"{"pid":123,"port":4789,"version":" 0.6.1 "}"#),
            Some(HubFile {
                port: 4789,
                version: Some("0.6.1".to_owned()),
            })
        );
        assert_eq!(
            parse_hub_file(br#"{"port":4789}"#),
            Some(HubFile {
                port: 4789,
                version: None,
            })
        );
        assert_eq!(
            parse_hub_file(br#"{"port":4789,"version":"   "}"#),
            Some(HubFile {
                port: 4789,
                version: None,
            })
        );
        assert_eq!(parse_hub_file(b"not-json"), None);
    }

    #[test]
    fn parses_cli_version_and_compares_semver() {
        assert_eq!(parse_cli_version("crossagents 0.6.1\n"), Some("0.6.1".to_owned()));
        assert_eq!(
            parse_cli_version("crossagents 0.6.1-rc.1"),
            Some("0.6.1-rc.1".to_owned())
        );
        assert_eq!(parse_cli_version("other 0.6.1"), None);
        assert_eq!(parse_cli_version("crossagents v0.6.1"), None);

        assert!(is_older_version("0.5.3", "0.6.1"));
        assert!(is_older_version("0.9.0", "0.10.0"));
        assert!(!is_older_version("0.6.1", "0.6.1"));
        assert!(!is_older_version("0.6.2", "0.6.1"));
        assert!(!is_older_version("junk", "0.6.1"));

        assert!(is_update_available(Some("0.5.3"), Some("0.6.1")));
        assert!(!is_update_available(Some("0.6.1"), Some("0.6.1")));
        assert!(!is_update_available(None, Some("0.6.1")));
        assert!(!is_update_available(Some("0.5.3"), None));
    }

    #[test]
    fn prune_old_versions_removes_only_other_semver_dirs() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        for dir in ["0.5.3", "0.6.0", "0.6.1", "custom"] {
            fs::create_dir_all(base.join(dir)).unwrap();
            fs::write(base.join(dir).join("marker"), b"x").unwrap();
        }
        fs::write(base.join("0.5.2"), b"file").unwrap();

        prune_old_versions(base, "0.6.1");

        assert!(!base.join("0.5.3").exists());
        assert!(!base.join("0.6.0").exists());
        assert!(base.join("0.6.1").is_dir());
        assert!(base.join("custom").is_dir());
        assert!(base.join("0.5.2").is_file());
    }

    #[test]
    fn formats_cli_failure_preferring_stderr_then_stdout_then_code() {
        assert_eq!(
            format_cli_failure_parts("启动本机 Hub", b"  db too new\n", b"ignored", Some(1)),
            "db too new"
        );
        assert_eq!(
            format_cli_failure_parts("启动本机 Hub", b"   ", b"port in use\n", Some(1)),
            "port in use"
        );
        assert_eq!(
            format_cli_failure_parts("启动本机 Hub", b"", b"", Some(42)),
            "启动本机 Hub失败（退出码 42）"
        );
        assert_eq!(
            format_cli_failure_parts("启动本机 Hub", b"", b"", None),
            "启动本机 Hub失败（进程异常终止）"
        );
    }

    #[test]
    fn should_replace_colliding_device_checks_os_offline_and_stale_id() {
        let now = time::OffsetDateTime::parse(
            "2026-12-02T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();

        assert!(should_replace_colliding_device(
            &device("d1", "MacBook", Some("macos"), None),
            "macos",
            None,
            now,
        ));
        assert!(should_replace_colliding_device(
            &device("d2", "MacBook", Some("macos"), Some("2026-12-02T11:58:00Z")),
            "macos",
            None,
            now,
        ));
        assert!(!should_replace_colliding_device(
            &device("d3", "MacBook", Some("macos"), Some("2026-12-02T11:59:00Z")),
            "macos",
            None,
            now,
        ));
        assert!(!should_replace_colliding_device(
            &device("d4", "MacBook", Some("macos"), Some("2026-12-02T11:59:45Z")),
            "macos",
            None,
            now,
        ));
        assert!(!should_replace_colliding_device(
            &device("d5", "MacBook", Some("ios"), Some("2026-12-02T11:00:00Z")),
            "macos",
            None,
            now,
        ));
        assert!(!should_replace_colliding_device(
            &device("d6", "MacBook", None, None),
            "macos",
            None,
            now,
        ));
        assert!(should_replace_colliding_device(
            &device("d-stale", "MacBook", Some("macos"), Some("2026-12-02T11:59:55Z")),
            "macos",
            Some("d-stale"),
            now,
        ));

        let mut revoked = device("d7", "MacBook", Some("macos"), None);
        revoked.revoked_at = Some("2026-12-02T11:50:00Z".to_owned());
        assert!(!should_replace_colliding_device(&revoked, "macos", Some("d7"), now));

        let list = vec![revoked, device("d-active", "  My-Mac ", Some("macos"), None)];
        assert_eq!(
            find_colliding_device(&list, "my-mac").map(|d| d.id.as_str()),
            Some("d-active")
        );
    }

    #[derive(Clone)]
    struct MockLocalHub {
        master_token: String,
        valid_device_token: String,
        devices: Arc<Mutex<Vec<Value>>>,
        delete_hits: Arc<AtomicUsize>,
        issue_hits: Arc<AtomicUsize>,
    }

    #[test]
    fn integration_probe_and_conflict_recovery_against_local_hub_server() {
        block_on(async {
            let my_os = client_os();
            let state = MockLocalHub {
                master_token: "master-tok".to_owned(),
                valid_device_token: "cad_valid_123456".to_owned(),
                devices: Arc::new(Mutex::new(vec![json!({
                    "id": "dev-old-offline",
                    "name": "OfficeMac",
                    "os": my_os,
                    "last_seen_at": "2020-01-01T00:00:00Z"
                })])),
                delete_hits: Arc::new(AtomicUsize::new(0)),
                issue_hits: Arc::new(AtomicUsize::new(0)),
            };

            async fn get_info(
                AxumState(st): AxumState<MockLocalHub>,
                headers: HeaderMap,
            ) -> (AxumStatusCode, Json<Value>) {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth == Some(format!("Bearer {}", st.valid_device_token).as_str()) {
                    (
                        AxumStatusCode::OK,
                        Json(json!({
                            "hub_id": "hub-local-test",
                            "version": "0.6.1",
                            "machine": { "os": "macos", "hostname": "OfficeMac.local" }
                        })),
                    )
                } else {
                    (
                        AxumStatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "unauthorized" })),
                    )
                }
            }

            async fn list_devices(
                AxumState(st): AxumState<MockLocalHub>,
                headers: HeaderMap,
            ) -> (AxumStatusCode, Json<Value>) {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                    return (
                        AxumStatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "unauthorized" })),
                    );
                }
                let list = st.devices.lock().unwrap().clone();
                (AxumStatusCode::OK, Json(json!({ "devices": list })))
            }

            async fn create_device(
                AxumState(st): AxumState<MockLocalHub>,
                headers: HeaderMap,
                Json(body): Json<Value>,
            ) -> (AxumStatusCode, Json<Value>) {
                st.issue_hits.fetch_add(1, Ordering::SeqCst);
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                    return (
                        AxumStatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "unauthorized" })),
                    );
                }
                let name = body["name"].as_str().unwrap_or_default().trim().to_owned();
                let mut devices = st.devices.lock().unwrap();
                if devices.iter().any(|d| {
                    d["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(&name))
                }) {
                    return (
                        AxumStatusCode::CONFLICT,
                        Json(json!({ "error": { "code": "conflict", "message": "already exists" } })),
                    );
                }
                let created = json!({ "id": "dev-fresh", "name": name });
                devices.push(created.clone());
                (
                    AxumStatusCode::OK,
                    Json(json!({ "device": created, "token": "cad_fresh_token_12345" })),
                )
            }

            async fn delete_device(
                AxumState(st): AxumState<MockLocalHub>,
                headers: HeaderMap,
                AxumPath(id): AxumPath<String>,
            ) -> AxumStatusCode {
                st.delete_hits.fetch_add(1, Ordering::SeqCst);
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if auth != Some(format!("Bearer {}", st.master_token).as_str()) {
                    return AxumStatusCode::UNAUTHORIZED;
                }
                let mut devices = st.devices.lock().unwrap();
                let before = devices.len();
                devices.retain(|d| d["id"].as_str() != Some(id.as_str()));
                if devices.len() < before {
                    AxumStatusCode::OK
                } else {
                    AxumStatusCode::NOT_FOUND
                }
            }

            let app = Router::new()
                .route("/v1/info", get(get_info))
                .route("/v1/devices", get(list_devices).post(create_device))
                .route("/v1/devices/{id}", delete(delete_device))
                .with_state(state.clone());

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = tauri::async_runtime::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            let url = format!("http://127.0.0.1:{port}");
            let client = test_client();

            let valid = probe_device_token(&client, &url, "cad_valid_123456")
                .await
                .unwrap();
            assert_eq!(
                valid.as_ref().and_then(|i| i.hub_id.as_deref()),
                Some("hub-local-test")
            );
            assert_eq!(state.issue_hits.load(Ordering::SeqCst), 0);

            assert!(
                probe_device_token(&client, &url, "cad_revoked")
                    .await
                    .unwrap()
                    .is_none()
            );

            let initial = issue_local_device(&client, &url, "master-tok", "OfficeMac")
                .await
                .unwrap();
            assert_eq!(initial.status(), StatusCode::CONFLICT);
            let recovered =
                recover_conflict_and_reissue(&client, &url, "master-tok", "OfficeMac", None)
                    .await
                    .unwrap();
            assert_eq!(recovered.status(), StatusCode::OK);
            let issued: IssuedPayload = recovered.json().await.unwrap();
            assert_eq!(issued.device.id, "dev-fresh");
            assert_eq!(state.delete_hits.load(Ordering::SeqCst), 1);

            let now_rfc3339 = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            *state.devices.lock().unwrap() = vec![json!({
                "id": "dev-live",
                "name": "OfficeMac",
                "os": my_os,
                "last_seen_at": now_rfc3339
            })];
            let err = recover_conflict_and_reissue(&client, &url, "master-tok", "OfficeMac", None)
                .await
                .unwrap_err();
            assert!(err.contains("同名在线客户端「OfficeMac」"), "{err}");
            assert_eq!(state.delete_hits.load(Ordering::SeqCst), 1);

            handle.abort();
        });
    }
}
