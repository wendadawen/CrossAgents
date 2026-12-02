use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::remote::{
    Connection, HubInfoPayload, IssuedPayload, Remote, client_os, enroll_direct_host,
};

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
}

#[derive(Deserialize)]
struct HubFile {
    port: u16,
}

#[derive(Serialize)]
struct IssueLocalDeviceRequest<'a> {
    name: &'a str,
    kind: &'static str,
    level: &'static str,
    os: &'static str,
}

fn hub_home() -> Result<PathBuf, String> {
    std::env::var_os("CROSSAGENTS_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".crossagents")))
        .ok_or_else(|| "无法确定 CrossAgents 数据目录".into())
}

fn hub_executable() -> &'static str {
    if cfg!(windows) {
        "crossagents.exe"
    } else {
        "crossagents"
    }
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
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(hub_executable());
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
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

fn run_cli(exe: &Path, args: &[&str], home: Option<&Path>) -> std::io::Result<std::process::Output> {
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

fn spawn_detached(exe: &Path, args: &[&str], home: &Path) -> std::io::Result<()> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("CROSSAGENTS_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000 | 0x00000008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    }
    command.spawn().map(|_| ())
}

#[cfg(feature = "bundled-hub")]
fn prepare_bundled_binary(shipped: &Path, home: &Path) -> std::io::Result<PathBuf> {
    let output = run_cli(shipped, &["--version"], None)?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text
        .trim()
        .strip_prefix("crossagents ")
        .filter(|v| {
            output.status.success()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
                && v.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
        .ok_or_else(|| std::io::Error::other("invalid bundled crossagents version"))?;
    let dir = home.join("bin").join(version);
    let target = dir.join(hub_executable());
    if target.is_file() {
        return Ok(target);
    }
    fs::create_dir_all(&dir)?;
    let partial = tempfile::NamedTempFile::new_in(&dir)?;
    fs::copy(shipped, partial.path())?;
    match partial.persist_noclobber(&target) {
        Ok(_) => Ok(target),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists && target.is_file() => {
            Ok(target)
        }
        Err(err) => Err(err.error),
    }
}

fn resolve_runnable_binary(#[cfg_attr(not(feature = "bundled-hub"), allow(unused_variables))] home: &Path) -> Result<PathBuf, String> {
    match locate_hub_binary() {
        #[cfg(feature = "bundled-hub")]
        Some(HubBinary::Bundled(shipped)) => prepare_bundled_binary(&shipped, home)
            .map_err(|err| format!("无法准备本机 crossagents 程序：{err}")),
        Some(HubBinary::Path(exe)) => Ok(exe),
        None => Err("未找到本机 crossagents 程序，请先安装或使用完整安装包".into()),
    }
}

fn read_local_hub_port_and_token(home: &Path) -> Option<(u16, Option<String>)> {
    let hub_bytes = fs::read(home.join("hub.json")).ok()?;
    let hub: HubFile = serde_json::from_slice(&hub_bytes).ok()?;
    let token = fs::read_to_string(home.join("token"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Some((hub.port, token))
}

async fn probe_local_hub(client: &Client) -> LocalHubStatus {
    let installed = locate_hub_binary().is_some();
    let probe_meta = tauri::async_runtime::spawn_blocking(|| {
        hub_home().ok().and_then(|home| read_local_hub_port_and_token(&home))
    })
    .await
    .ok()
    .flatten();
    let Some((port, token)) = probe_meta else {
        return LocalHubStatus {
            installed,
            running: false,
            url: None,
            hub_id: None,
            hostname: None,
        };
    };
    let url = format!("http://127.0.0.1:{port}");
    if let Some(token) = token {
        if let Ok(resp) = client
            .get(format!("{url}/v1/info"))
            .bearer_auth(token)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            && resp.status().is_success()
        {
            let info = resp.json::<HubInfoPayload>().await.ok();
            return LocalHubStatus {
                installed,
                running: true,
                url: Some(url),
                hub_id: info
                    .as_ref()
                    .and_then(|i| i.hub_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                hostname: info
                    .as_ref()
                    .and_then(|i| i.machine.as_ref())
                    .and_then(|m| m.hostname.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            };
        }
    } else if client
        .get(format!("{url}/v1/health"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
    {
        return LocalHubStatus {
            installed,
            running: true,
            url: Some(url),
            hub_id: None,
            hostname: None,
        };
    }
    LocalHubStatus {
        installed,
        running: false,
        url: None,
        hub_id: None,
        hostname: None,
    }
}

async fn ensure_local_hub_started(client: &Client) -> Result<LocalHubStatus, String> {
    let status = probe_local_hub(client).await;
    if status.running {
        return Ok(status);
    }
    tauri::async_runtime::spawn_blocking(|| -> Result<(), String> {
        let home = hub_home()?;
        let exe = resolve_runnable_binary(&home)?;
        spawn_detached(&exe, &["hub", "start"], &home)
            .map_err(|err| format!("无法启动本机 Hub：{err}"))
    })
    .await
    .map_err(|err| err.to_string())??;

    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let next = probe_local_hub(client).await;
        if next.running {
            return Ok(next);
        }
    }
    Err("等待本机 Hub 启动超时，请检查日志或手动运行 crossagents hub start".into())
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
        let exe = resolve_runnable_binary(&home)?;
        let output =
            run_cli(&exe, &["hub", "stop"], Some(&home)).map_err(|err| format!("停止本机 Hub 失败：{err}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Err(if stderr.is_empty() {
                "停止本机 Hub 失败".into()
            } else {
                stderr
            })
        }
    })
    .await
    .map_err(|err| err.to_string())??;
    Ok(probe_local_hub(&client).await)
}

#[tauri::command]
pub async fn local_hub_connect(
    app: AppHandle,
    client: State<'_, Client>,
    remote: State<'_, Remote>,
) -> Result<Connection, String> {
    let status = ensure_local_hub_started(&client).await?;
    let (port, master_token) = tauri::async_runtime::spawn_blocking(|| -> Result<(u16, String), String> {
        let home = hub_home()?;
        let Some((port, Some(token))) = read_local_hub_port_and_token(&home) else {
            return Err("无法读取本机 Hub 端口或凭据文件".into());
        };
        Ok((port, token))
    })
    .await
    .map_err(|err| err.to_string())??;

    let url = status.url.unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
    let client_name = remote.client_name();
    let response = client
        .post(format!("{url}/v1/devices"))
        .bearer_auth(master_token)
        .header("x-crossagents-client-os", client_os())
        .timeout(Duration::from_secs(5))
        .json(&IssueLocalDeviceRequest {
            name: &client_name,
            kind: "client",
            level: "admin",
            os: client_os(),
        })
        .send()
        .await
        .map_err(|err| format!("无法向本机 Hub 签发客户端凭据：{}", err.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("本机 Hub 签发客户端凭据失败（HTTP {}）", response.status()));
    }
    let issued = response
        .json::<IssuedPayload>()
        .await
        .map_err(|_| "本机 Hub 返回了无效的凭据响应".to_owned())?;

    enroll_direct_host(&app, &client, &remote, url, issued).await
}
