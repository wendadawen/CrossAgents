use std::{fs, io::Write, path::Path, process::Stdio, sync::LazyLock};

use regex::Regex;
use reqwest::{RequestBuilder, Url};

use crate::Hub;

use super::types::{LOCAL_HOST_ID, Route, Saved, SavedHost, SavedV1, default_local_id};

static DEVICE_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9][A-Za-z0-9._-]{0,63}\z").expect("device name regex"));
static TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_.-]{8,256}\z").expect("token regex"));
static PAIR_CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\Aca1-[A-Za-z0-9_-]{1,4096}\z").expect("pair code regex"));

pub(super) fn route_endpoint(route: &Route) -> &str {
    match route {
        Route::Link { link } => &link.endpoint,
    }
}

pub(super) fn normalize_alias(alias: Option<&str>) -> Option<String> {
    alias
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

pub(crate) fn clean_host_name(alias: Option<&str>, raw_host: &str) -> String {
    if let Some(alias) = normalize_alias(alias) {
        return alias;
    }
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

pub(super) fn persist_saved(file: &Path, saved: &Saved) -> Result<(), String> {
    let persist = || -> Result<(), Box<dyn std::error::Error>> {
        let parent = file.parent().ok_or("missing app data directory")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temp, saved)?;
        temp.flush()?;
        temp.persist(file)?;
        Ok(())
    };
    persist().map_err(|err| format!("无法保存配对设置：{err}"))
}

pub(super) fn normalize_saved(mut saved: Saved) -> Saved {
    saved.local_alias = normalize_alias(saved.local_alias.as_deref());
    for host in &mut saved.hosts {
        host.alias = normalize_alias(host.alias.as_deref());
    }
    if saved.active_host_id != LOCAL_HOST_ID
        && !saved.hosts.iter().any(|h| h.id == saved.active_host_id)
    {
        saved.active_host_id = default_local_id();
    }
    saved
}

pub(super) fn migrate_v1(v1: SavedV1) -> Saved {
    match v1.pairing {
        Some(pairing) => {
            let id = pairing.device_id.clone();
            let active_host_id = if v1.remote {
                id.clone()
            } else {
                default_local_id()
            };
            Saved {
                active_host_id,
                local_alias: None,
                hosts: vec![SavedHost {
                    id,
                    alias: None,
                    pairing,
                }],
            }
        }
        None => Saved::default(),
    }
}

pub(super) fn load_or_migrate_saved(v2_file: &Path, v1_file: &Path) -> Saved {
    if let Ok(bytes) = fs::read(v2_file)
        && let Ok(saved) = serde_json::from_slice::<Saved>(&bytes)
    {
        return normalize_saved(saved);
    }
    if let Ok(bytes) = fs::read(v1_file)
        && let Ok(v1) = serde_json::from_slice::<SavedV1>(&bytes)
    {
        let migrated = normalize_saved(migrate_v1(v1));
        let _ = persist_saved(v2_file, &migrated);
        return migrated;
    }
    Saved::default()
}

pub(super) fn resolved_active_host_id(saved: &Saved) -> &str {
    if saved.active_host_id != LOCAL_HOST_ID
        && saved.hosts.iter().any(|h| h.id == saved.active_host_id)
    {
        &saved.active_host_id
    } else {
        LOCAL_HOST_ID
    }
}

pub(super) fn device_name(name: &str) -> Result<(), String> {
    if DEVICE_NAME_RE.is_match(name) {
        Ok(())
    } else {
        Err("设备名无效".into())
    }
}

pub(super) fn validate_token(token: &str) -> Result<(), String> {
    if TOKEN_RE.is_match(token) {
        Ok(())
    } else {
        Err("主机没有提供有效的设备凭据".into())
    }
}

pub(super) fn validate_pair_code(code: &str) -> Result<(), String> {
    if PAIR_CODE_RE.is_match(code) {
        Ok(())
    } else {
        Err("这不是有效的 CrossAgents 配对码".into())
    }
}

pub(super) fn default_device_name() -> String {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    if raw.trim().is_empty() {
        raw = std::process::Command::new("scutil")
            .args(["--get", "LocalHostName"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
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
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
    }
    let name: String = raw
        .trim()
        .strip_suffix(".local")
        .unwrap_or(raw.trim())
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || "._-".contains(character) {
                character
            } else {
                '-'
            }
        })
        .take(58)
        .collect();
    let name = name.trim_matches(['.', '_', '-']);
    if name.is_empty() {
        if cfg!(target_os = "macos") {
            "Mac".into()
        } else {
            "CrossAgents".into()
        }
    } else {
        name.to_owned()
    }
}

pub(super) fn credential(id: &str) -> Result<keyring::Entry, String> {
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

pub(super) fn loopback(port: u16) -> Url {
    Url::parse(&format!("http://127.0.0.1:{port}")).expect("valid loopback port")
}

pub(crate) fn client_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    }
}

pub(crate) fn client_headers(request: RequestBuilder, hub: &Hub) -> RequestBuilder {
    if hub.remote_generation.is_some() {
        request.header("x-crossagents-client-os", client_os())
    } else {
        request
    }
}
