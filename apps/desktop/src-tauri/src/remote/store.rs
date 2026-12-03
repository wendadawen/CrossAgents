use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;
use reqwest::{RequestBuilder, Url};

use super::types::{Route, Saved};

static TOKEN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_.-]{8,256}\z").ok());
static PAIR_CODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\Aca1-[A-Za-z0-9_-]{1,4096}\z").ok());

pub(super) fn normalize_hub_id(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn validate_direct_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).map_err(|_| "Hub 地址无效".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err("Hub 地址必须是有效的 http:// 或 https:// 网址".into());
    }
    Ok(trimmed.to_owned())
}

pub(super) fn normalize_direct_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let Ok(url) = Url::parse(trimmed) else {
        return trimmed.to_ascii_lowercase();
    };
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let path = url.path().trim_end_matches('/');
    format!("{}://{host}{port}{path}", url.scheme().to_ascii_lowercase())
}

pub(super) fn route_identity(route: &Route) -> String {
    match route {
        Route::Link { link } => format!("link:{}", link.endpoint.trim()),
        Route::Direct { url } => format!("direct:{}", normalize_direct_url(url)),
    }
}

pub(super) fn strip_mdns_suffix(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('.');
    loop {
        let lower = s.to_ascii_lowercase();
        if lower.ends_with(".local") {
            s = &s[..s.len() - ".local".len()];
        } else if lower.ends_with(".lan") {
            s = &s[..s.len() - ".lan".len()];
        } else {
            break;
        }
        s = s.trim_end_matches('.');
    }
    s.to_owned()
}

pub(super) fn clean_host_name(raw_host: &str) -> String {
    strip_mdns_suffix(raw_host)
}

pub(super) fn normalize_os(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" | "mac" => Some("macos"),
        "windows" | "win32" | "win" => Some("windows"),
        "linux" => Some("linux"),
        _ => None,
    }
}

/// Validates a client/device name matching Hub's exact Unicode rules:
/// trimmed, 1..=64 chars, no control characters.
pub(super) fn validate_client_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    let count = trimmed.chars().count();
    if count == 0 {
        return Err("客户端名称不能为空".into());
    }
    if count > 64 {
        return Err("客户端名称不能超过 64 个字符".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("客户端名称不能包含控制字符".into());
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_device_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 128
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("设备 ID 无效".into());
    }
    Ok(())
}

pub(super) fn validate_token(token: &str) -> Result<(), String> {
    if TOKEN_RE.as_ref().is_some_and(|re| re.is_match(token)) {
        Ok(())
    } else {
        Err("Hub 没有提供有效的客户端凭据".into())
    }
}

pub(super) fn validate_pair_code(code: &str) -> Result<(), String> {
    if PAIR_CODE_RE.as_ref().is_some_and(|re| re.is_match(code)) {
        Ok(())
    } else {
        Err("这不是有效的 CrossAgents 配对码".into())
    }
}

pub(super) fn default_client_name() -> String {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    if raw.trim().is_empty() {
        raw = std::process::Command::new("scutil")
            .args(["--get", "LocalHostName"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
    }
    #[cfg(unix)]
    if raw.trim().is_empty() {
        raw = std::process::Command::new("hostname")
            .arg("-s")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
    }
    let cleaned: String = strip_mdns_suffix(&raw)
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        if cfg!(target_os = "macos") {
            "Mac".into()
        } else if cfg!(windows) {
            "Windows".into()
        } else {
            "CrossAgents".into()
        }
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn persist_saved_bytes(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let persist = || -> Result<(), Box<dyn std::error::Error>> {
        let parent = file.parent().ok_or("missing app data directory")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(bytes)?;
        temp.flush()?;
        temp.persist(file)?;
        Ok(())
    };
    persist().map_err(|err| format!("无法保存配对设置：{err}"))
}

pub(super) async fn write_saved_bytes(file: PathBuf, bytes: Vec<u8>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || persist_saved_bytes(&file, &bytes))
        .await
        .map_err(|err| err.to_string())?
}

pub(super) fn normalize_saved(mut saved: Saved) -> Saved {
    saved.client_name =
        validate_client_name(&saved.client_name).unwrap_or_else(|_| default_client_name());

    let mut seen_ids = HashSet::new();
    let mut seen_hub_ids = HashSet::new();
    let active_wanted = saved.active_host_id.clone();

    // First ensure the active host wins if duplicate hub_ids exist on disk.
    let mut deduped = Vec::with_capacity(saved.hosts.len());
    for mut host in saved.hosts.drain(..) {
        host.hub_id = normalize_hub_id(host.hub_id.as_deref());
        if !seen_ids.insert(host.id.clone()) {
            continue;
        }
        if let Some(hub_id) = host.hub_id.clone()
            && !seen_hub_ids.insert(hub_id.clone())
        {
            if host.id == active_wanted
                && let Some(pos) = deduped
                    .iter()
                    .position(|h: &super::types::SavedHost| h.hub_id.as_deref() == Some(&hub_id))
            {
                deduped[pos] = host;
            }
            continue;
        }
        deduped.push(host);
    }
    saved.hosts = deduped;

    if !saved.hosts.iter().any(|h| h.id == saved.active_host_id) {
        saved.active_host_id = saved
            .hosts
            .first()
            .map(|h| h.id.clone())
            .unwrap_or_default();
    }
    saved
}

pub(super) fn load_saved(file: &Path) -> Saved {
    if let Ok(bytes) = fs::read(file)
        && let Ok(saved) = serde_json::from_slice::<Saved>(&bytes)
    {
        return normalize_saved(saved);
    }
    normalize_saved(Saved::default())
}

pub(super) fn resolved_active_host_id(saved: &Saved) -> &str {
    if !saved.active_host_id.is_empty()
        && saved.hosts.iter().any(|h| h.id == saved.active_host_id)
    {
        &saved.active_host_id
    } else {
        saved.hosts.first().map_or("", |h| h.id.as_str())
    }
}

pub(crate) fn credential(id: &str) -> Result<keyring::Entry, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("当前系统没有配置配对凭据存储".into());
    }
    keyring::Entry::new("dev.crossagents.tauri.remote", id).map_err(|err| err.to_string())
}

pub(super) fn delete_credential_bg(device_id: String) {
    #[cfg(test)]
    {
        let _ = device_id;
    }
    #[cfg(not(test))]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let _ = credential(&device_id)
                .and_then(|entry| entry.delete_credential().map_err(|err| err.to_string()));
        });
    }
}

pub(super) fn loopback(port: u16) -> Result<Url, String> {
    Url::parse(&format!("http://127.0.0.1:{port}")).map_err(|err| err.to_string())
}

pub(crate) fn client_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    }
}

pub(crate) fn client_headers(request: RequestBuilder) -> RequestBuilder {
    request.header("x-crossagents-client-os", client_os())
}
