use std::fs;
use std::path::PathBuf;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

const BUILTIN_MIRRORS: &[&str] = &["https://ghfast.top/", "https://gh-proxy.org/"];

const GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "uploads.github.com",
    "raw.githubusercontent.com",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MirrorMode {
    Direct,
    Custom,
    #[default]
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorConfigView {
    pub mode: MirrorMode,
    pub custom_url: String,
    pub builtin_mirrors: &'static [&'static str],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct MirrorConfig {
    #[serde(default)]
    pub(super) mode: MirrorMode,
    #[serde(default)]
    pub(super) custom_url: String,
    /// Install a downloaded update by itself (when the person is away, or on quit). On by default.
    #[serde(default = "default_auto_install")]
    pub(super) auto_install: bool,
}

fn default_auto_install() -> bool {
    true
}

impl Default for MirrorConfig {
    fn default() -> Self {
        Self {
            mode: MirrorMode::default(),
            custom_url: String::new(),
            auto_install: default_auto_install(),
        }
    }
}

pub(super) fn normalize_mirror_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(|h| h.is_empty()) {
        return None;
    }
    let has_at_in_authority = trimmed
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .is_some_and(|authority| authority.contains('@'));
    if has_at_in_authority
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let base = parsed.as_str().trim_end_matches('/');
    Some(format!("{base}/"))
}

pub(super) fn apply_mirror_prefix(prefix: Option<&str>, target: &Url) -> Url {
    let Some(raw_prefix) = prefix else {
        return target.clone();
    };
    let Some(clean_prefix) = normalize_mirror_prefix(raw_prefix) else {
        return target.clone();
    };
    let is_github_host = target.scheme() == "https"
        && target
            .host_str()
            .is_some_and(|h| GITHUB_HOSTS.iter().any(|g| g.eq_ignore_ascii_case(h)));
    if !is_github_host {
        return target.clone();
    }
    Url::parse(&format!("{clean_prefix}{target}")).unwrap_or_else(|_| target.clone())
}

fn mirror_config_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join("updater.json"))
}

fn decode_mirror_config(bytes: Option<Vec<u8>>) -> MirrorConfig {
    let Some(bytes) = bytes else {
        return MirrorConfig::default();
    };
    let mut cfg: MirrorConfig = serde_json::from_slice(&bytes).unwrap_or_default();
    cfg.custom_url = normalize_mirror_prefix(&cfg.custom_url).unwrap_or_default();
    cfg
}

pub(super) async fn load_mirror_config(app: &AppHandle) -> MirrorConfig {
    let Some(path) = mirror_config_path(app) else {
        return MirrorConfig::default();
    };
    decode_mirror_config(tokio::fs::read(path).await.ok())
}

/// Synchronous twin for the quit path, which runs outside any async context.
pub(super) fn load_mirror_config_blocking(app: &AppHandle) -> MirrorConfig {
    let Some(path) = mirror_config_path(app) else {
        return MirrorConfig::default();
    };
    decode_mirror_config(fs::read(path).ok())
}

pub(super) async fn save_mirror_config(app: &AppHandle, cfg: &MirrorConfig) -> Result<(), String> {
    let path = mirror_config_path(app).ok_or_else(|| "无法定位应用配置目录".to_owned())?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    let body = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    tokio::fs::write(path, body)
        .await
        .map_err(|e| format!("保存下载加速配置失败：{e}"))
}

pub(super) fn mirror_config_view(cfg: &MirrorConfig) -> MirrorConfigView {
    MirrorConfigView {
        mode: cfg.mode,
        custom_url: cfg.custom_url.clone(),
        builtin_mirrors: BUILTIN_MIRRORS,
    }
}

fn push_unique_attempt(out: &mut Vec<(Option<String>, bool)>, item: (Option<String>, bool)) {
    if !out.contains(&item) {
        out.push(item);
    }
}

pub(super) fn build_check_attempts(
    cfg: &MirrorConfig,
    has_proxy: bool,
) -> Vec<(Option<String>, bool)> {
    let mut attempts = Vec::new();
    match cfg.mode {
        MirrorMode::Custom => {
            if let Some(custom) = normalize_mirror_prefix(&cfg.custom_url) {
                push_unique_attempt(&mut attempts, (Some(custom), false));
            }
            for m in BUILTIN_MIRRORS {
                push_unique_attempt(&mut attempts, (Some((*m).to_owned()), false));
            }
            if has_proxy {
                push_unique_attempt(&mut attempts, (None, true));
            }
            push_unique_attempt(&mut attempts, (None, false));
        }
        MirrorMode::Auto => {
            // Try direct China release mirrors first so users with slow system proxies still get fast checks/downloads.
            for m in BUILTIN_MIRRORS {
                push_unique_attempt(&mut attempts, (Some((*m).to_owned()), false));
            }
            if has_proxy {
                push_unique_attempt(&mut attempts, (None, true));
            }
            push_unique_attempt(&mut attempts, (None, false));
        }
        MirrorMode::Direct => {
            if has_proxy {
                push_unique_attempt(&mut attempts, (None, true));
            }
            push_unique_attempt(&mut attempts, (None, false));
        }
    }
    attempts
}

pub(super) fn build_download_urls(
    winning_prefix: Option<&str>,
    cfg: &MirrorConfig,
    original: &Url,
) -> Vec<Url> {
    let mut urls = Vec::new();
    let mut push_url = |url: Url| {
        if !urls.contains(&url) {
            urls.push(url);
        }
    };
    if cfg.mode == MirrorMode::Direct {
        push_url(original.clone());
        return urls;
    }
    match winning_prefix {
        Some(prefix) => push_url(apply_mirror_prefix(Some(prefix), original)),
        None => push_url(original.clone()),
    }
    if cfg.mode == MirrorMode::Custom
        && let Some(custom) = normalize_mirror_prefix(&cfg.custom_url)
    {
        push_url(apply_mirror_prefix(Some(&custom), original));
    }
    for m in BUILTIN_MIRRORS {
        push_url(apply_mirror_prefix(Some(m), original));
    }
    push_url(original.clone());
    urls
}

fn normalize_proxy(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (default_scheme, chosen) = if trimmed.contains('=') {
        let mut https = None;
        let mut http = None;
        let mut socks = None;
        for part in trimmed.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            match k.trim().to_ascii_lowercase().as_str() {
                "https" => https = Some(("http", v)),
                "http" => http = Some(("http", v)),
                "socks" => socks = Some(("socks5", v)),
                _ => {}
            }
        }
        https.or(http).or(socks)?
    } else {
        ("http", trimmed)
    };
    let with_scheme = if chosen.contains("://") {
        chosen.to_owned()
    } else {
        format!("{default_scheme}://{chosen}")
    };
    Url::parse(&with_scheme).ok()
}

pub(super) fn system_proxy_url() -> Option<Url> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(key)
            && let Some(url) = normalize_proxy(&val)
        {
            return Some(url);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let query = |name: &str| -> Option<String> {
            let out = Command::new("reg")
                .creation_flags(0x08000000)
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                    "/v",
                    name,
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines().find_map(|line| {
                let mut parts = line.split_whitespace();
                if !parts.next()?.eq_ignore_ascii_case(name) {
                    return None;
                }
                let kind = parts.next()?;
                let at = line.find(kind)? + kind.len();
                Some(line[at..].trim().to_owned())
            })
        };
        let enabled = query("ProxyEnable").is_some_and(|v| v == "0x1" || v == "1");
        if enabled
            && let Some(server) = query("ProxyServer")
            && let Some(url) = normalize_proxy(&server)
        {
            return Some(url);
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        if let Ok(out) = Command::new("scutil")
            .arg("--proxy")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let get = |key: &str| -> Option<String> {
                text.lines().find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    (k.trim() == key).then(|| v.trim().to_owned())
                })
            };
            for (en, host, port, scheme) in [
                ("HTTPSEnable", "HTTPSProxy", "HTTPSPort", "http"),
                ("HTTPEnable", "HTTPProxy", "HTTPPort", "http"),
                ("SOCKSEnable", "SOCKSProxy", "SOCKSPort", "socks5"),
            ] {
                if get(en).as_deref() == Some("1")
                    && let (Some(h), Some(p)) = (get(host), get(port))
                    && !h.is_empty()
                    && !p.is_empty()
                    && let Some(url) = normalize_proxy(&format!("{scheme}://{h}:{p}"))
                {
                    return Some(url);
                }
            }
        }
    }
    None
}
