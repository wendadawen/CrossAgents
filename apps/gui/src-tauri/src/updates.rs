use std::fs;
use std::path::PathBuf;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State, Webview, ipc::Channel};
use tauri_plugin_updater::{Update, UpdaterExt};

const BUILTIN_MIRRORS: &[&str] = &[
    "https://ghfast.top/",
    "https://gh-proxy.org/",
];

const GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "uploads.github.com",
    "raw.githubusercontent.com",
];

#[derive(Clone, Debug, Deserialize, Serialize)]
struct MirrorConfig {
    #[serde(default = "default_mirror_mode")]
    mode: String,
    #[serde(default)]
    custom_url: String,
}

fn default_mirror_mode() -> String {
    "auto".to_owned()
}

impl Default for MirrorConfig {
    fn default() -> Self {
        Self {
            mode: default_mirror_mode(),
            custom_url: String::new(),
        }
    }
}

fn normalize_mirror_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(|h| h.is_empty()) {
        return None;
    }
    let base = parsed.as_str().trim_end_matches('/');
    Some(format!("{base}/"))
}

fn apply_mirror_prefix(prefix: Option<&str>, target: &Url) -> Url {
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

fn mirror_config_path() -> Option<PathBuf> {
    crate::hub_home().ok().map(|home| home.join("updater.json"))
}

fn load_mirror_config() -> MirrorConfig {
    let Some(path) = mirror_config_path() else {
        return MirrorConfig::default();
    };
    let Ok(bytes) = fs::read(path) else {
        return MirrorConfig::default();
    };
    let mut cfg: MirrorConfig = serde_json::from_slice(&bytes).unwrap_or_default();
    if !matches!(cfg.mode.as_str(), "auto" | "direct" | "custom") {
        cfg.mode = default_mirror_mode();
    }
    cfg.custom_url = normalize_mirror_prefix(&cfg.custom_url).unwrap_or_default();
    cfg
}

fn save_mirror_config(cfg: &MirrorConfig) -> Result<(), String> {
    let path = mirror_config_path().ok_or_else(|| "无法定位应用配置目录".to_owned())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    let body = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, body).map_err(|e| format!("保存下载加速配置失败：{e}"))
}

fn mirror_config_json(cfg: &MirrorConfig) -> Value {
    json!({
        "mode": cfg.mode,
        "customUrl": cfg.custom_url,
        "builtinMirrors": BUILTIN_MIRRORS,
    })
}

fn push_unique_attempt(out: &mut Vec<(Option<String>, bool)>, item: (Option<String>, bool)) {
    if !out.contains(&item) {
        out.push(item);
    }
}

fn build_check_attempts(cfg: &MirrorConfig, has_proxy: bool) -> Vec<(Option<String>, bool)> {
    let mut attempts = Vec::new();
    match cfg.mode.as_str() {
        "custom" => {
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
        "auto" => {
            // Try direct China release mirrors first so users with slow system proxies still get fast checks/downloads.
            for m in BUILTIN_MIRRORS {
                push_unique_attempt(&mut attempts, (Some((*m).to_owned()), false));
            }
            if has_proxy {
                push_unique_attempt(&mut attempts, (None, true));
            }
            push_unique_attempt(&mut attempts, (None, false));
        }
        _ => {
            if has_proxy {
                push_unique_attempt(&mut attempts, (None, true));
            }
            push_unique_attempt(&mut attempts, (None, false));
        }
    }
    attempts
}

fn build_download_urls(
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
    if cfg.mode == "direct" {
        push_url(original.clone());
        return urls;
    }
    if let Some(prefix) = winning_prefix {
        push_url(apply_mirror_prefix(Some(prefix), original));
    } else if cfg.mode == "auto" {
        for m in BUILTIN_MIRRORS {
            push_url(apply_mirror_prefix(Some(m), original));
        }
        push_url(original.clone());
    }
    if cfg.mode == "custom"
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

fn system_proxy_url() -> Option<Url> {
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

#[derive(Default)]
pub struct Updates {
    current: Mutex<Value>,
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    install_failed: AtomicBool,
    watcher: Mutex<Option<Channel<Value>>>,
    operation: tokio::sync::Mutex<()>,
}

fn configured_endpoints(app: &AppHandle) -> Vec<Url> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config["endpoints"].as_array())
        .map(|endpoints| {
            endpoints
                .iter()
                .filter_map(|v| v.as_str())
                .filter_map(|s| Url::parse(s).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn configured(app: &AppHandle) -> bool {
    app.config().plugins.0.get("updater").is_some_and(|config| {
        config["pubkey"].as_str().is_some_and(|key| !key.is_empty())
            && config["endpoints"]
                .as_array()
                .is_some_and(|endpoints| !endpoints.is_empty())
    })
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn state(app: &AppHandle, updates: &Updates) -> Value {
    let version = app.package_info().version.to_string();
    if !configured(app) {
        return json!({ "state": "manual", "current": version, "reason": "此预览版使用手动更新" });
    }
    let saved = updates.current.lock().expect("update state");
    if saved.is_null() {
        json!({ "state": "idle", "current": version })
    } else {
        saved.clone()
    }
}

pub fn current_state(app: &AppHandle) -> Value {
    state(app, &app.state::<Updates>())
}

fn publish(
    app: &AppHandle,
    updates: &Updates,
    events: Option<&Channel<Value>>,
    value: Value,
) -> Value {
    *updates.current.lock().expect("update state") = value.clone();
    let has_watcher = {
        let watcher = updates.watcher.lock().expect("update watcher");
        if let Some(watcher) = watcher.as_ref() {
            let _ = watcher.send(value.clone());
            true
        } else {
            false
        }
    };
    if !has_watcher && let Some(channel) = events {
        let _ = channel.send(value.clone());
    }
    crate::desktop::refresh_tray(app);
    value
}

#[tauri::command]
pub fn updates_get(app: AppHandle, updates: State<'_, Updates>) -> Value {
    state(&app, &updates)
}

#[tauri::command]
pub fn updates_watch(
    webview: Webview,
    app: AppHandle,
    updates: State<'_, Updates>,
    events: Channel<Value>,
) {
    if webview.label() == "main" {
        let current = state(&app, &updates);
        let _ = events.send(current);
        *updates.watcher.lock().expect("update watcher") = Some(events);
    }
}

async fn run_check(app: &AppHandle, updates: &Updates, events: Option<&Channel<Value>>) -> Value {
    if !configured(app) {
        return state(app, updates);
    }
    let Ok(_operation) = updates.operation.try_lock() else {
        return state(app, updates);
    };
    let current = app.package_info().version.to_string();
    let is_ready_state =
        updates.current.lock().expect("update state")["state"].as_str() == Some("ready");
    {
        let mut ready = updates.ready.lock().expect("downloaded update");
        let keep_cached =
            is_ready_state || updates.install_failed.swap(false, Ordering::Relaxed);
        if keep_cached && let Some((ref cached_update, _)) = *ready {
            let version = cached_update.version.clone();
            drop(ready);
            return publish(
                app,
                updates,
                events,
                json!({ "state": "ready", "current": current, "version": version }),
            );
        }
        *ready = None;
    }
    publish(
        app,
        updates,
        events,
        json!({ "state": "checking", "current": current }),
    );
    let result = async {
        let proxy = tauri::async_runtime::spawn_blocking(system_proxy_url)
            .await
            .ok()
            .flatten();
        let mirror_cfg = tauri::async_runtime::spawn_blocking(load_mirror_config)
            .await
            .unwrap_or_default();
        let base_endpoints = configured_endpoints(app);
        let attempts = build_check_attempts(&mirror_cfg, proxy.is_some());

        let mut checked: Option<(Option<Update>, Option<String>)> = None;
        let mut last_error: Option<String> = None;

        for (prefix, use_proxy) in &attempts {
            let mut builder = app.updater_builder().timeout(Duration::from_secs(180));
            if *use_proxy
                && let Some(proxy_url) = proxy.as_ref()
            {
                if proxy_url.scheme().starts_with("socks") {
                    eprintln!(
                        "[updates] skipping unsupported SOCKS proxy scheme: {}",
                        proxy_url.scheme()
                    );
                } else {
                    builder = builder.proxy(proxy_url.clone());
                }
            }
            if !base_endpoints.is_empty() {
                let mapped: Vec<Url> = base_endpoints
                    .iter()
                    .map(|url| apply_mirror_prefix(prefix.as_deref(), url))
                    .collect();
                match builder.endpoints(mapped) {
                    Ok(next) => builder = next,
                    Err(err) => {
                        last_error = Some(err.to_string());
                        continue;
                    }
                }
            }
            let updater = match builder.build() {
                Ok(updater) => updater,
                Err(err) => {
                    last_error = Some(err.to_string());
                    continue;
                }
            };
            match tokio::time::timeout(Duration::from_secs(15), updater.check()).await {
                Ok(Ok(found)) => {
                    checked = Some((found, prefix.clone()));
                    break;
                }
                Ok(Err(err)) => {
                    last_error = Some(err.to_string());
                }
                Err(_) => {
                    last_error = Some("检查更新请求超时（15 秒）".to_owned());
                }
            }
        }

        let (maybe_update, winning_prefix) = match checked {
            Some(ok) => ok,
            None => {
                return Err(last_error.unwrap_or_else(|| "无法获取有效的更新清单".to_owned()));
            }
        };
        let Some(mut update) = maybe_update else {
            return Ok(json!({ "state": "latest", "current": current, "checked_at": now() }));
        };

        let version = update.version.clone();
        let original_download_url = update.download_url.clone();
        let download_urls =
            build_download_urls(winning_prefix.as_deref(), &mirror_cfg, &original_download_url);

        let mut downloaded_bytes: Option<Vec<u8>> = None;
        let mut download_error: Option<String> = None;
        for candidate_url in download_urls {
            update.download_url = candidate_url;
            publish(
                app,
                updates,
                events,
                json!({ "state": "downloading", "current": current, "version": version, "percent": 0 }),
            );
            let mut downloaded = 0_u64;
            let mut previous = 0;
            match update
                .download(
                    |length, total| {
                        downloaded += length as u64;
                        if let Some(total) = total.filter(|total| *total > 0) {
                            let percent = (100 * downloaded / total).min(100);
                            if percent != previous {
                                previous = percent;
                                publish(
                                    app,
                                    updates,
                                    events,
                                    json!({ "state": "downloading", "current": current, "version": version, "percent": percent }),
                                );
                            }
                        }
                    },
                    || {},
                )
                .await
            {
                Ok(bytes) => {
                    downloaded_bytes = Some(bytes);
                    break;
                }
                Err(err) => {
                    download_error = Some(err.to_string());
                }
            }
        }

        let Some(bytes) = downloaded_bytes else {
            return Err(download_error.unwrap_or_else(|| "下载安装包失败".to_owned()));
        };
        updates.install_failed.store(false, Ordering::Relaxed);
        *updates.ready.lock().expect("downloaded update") = Some((update, bytes));
        Ok::<_, String>(
            json!({ "state": "ready", "current": current, "version": version }),
        )
    }
    .await;
    let next = result.unwrap_or_else(|message| {
        json!({
            "state": "error", "current": current, "message": message, "checked_at": now(),
        })
    });
    publish(app, updates, events, next)
}

async fn run_install(
    app: &AppHandle,
    updates: &Updates,
    events: Option<&Channel<Value>>,
) -> Result<(), String> {
    let _operation = updates
        .operation
        .try_lock()
        .map_err(|_| "正在处理另一个更新")?;
    let (update, bytes) = updates
        .ready
        .lock()
        .expect("downloaded update")
        .take()
        .ok_or("还没有下载可安装的更新")?;
    let current = app.package_info().version.to_string();
    let version = update.version.clone();
    publish(
        app,
        updates,
        events,
        json!({ "state": "installing", "current": current, "version": version }),
    );
    let (res, update, bytes) = tauri::async_runtime::spawn_blocking(move || {
        let res = update.install(&bytes);
        (res, update, bytes)
    })
    .await
    .map_err(|err| err.to_string())?;
    if let Err(error) = res {
        updates.install_failed.store(true, Ordering::Relaxed);
        *updates.ready.lock().expect("downloaded update") = Some((update, bytes));
        publish(
            app,
            updates,
            events,
            json!({
                "state": "error", "current": current, "message": error.to_string(), "checked_at": now(),
            }),
        );
        return Err(error.to_string());
    }
    app.state::<crate::remote::Remote>().stop();
    app.restart();
}

#[tauri::command]
pub async fn updates_check(
    app: AppHandle,
    updates: State<'_, Updates>,
    events: Channel<Value>,
) -> Result<Value, String> {
    Ok(run_check(&app, &updates, Some(&events)).await)
}

#[tauri::command]
pub async fn updates_install(
    app: AppHandle,
    updates: State<'_, Updates>,
    events: Channel<Value>,
) -> Result<(), String> {
    run_install(&app, &updates, Some(&events)).await
}

#[tauri::command]
pub fn updates_get_mirror() -> Value {
    mirror_config_json(&load_mirror_config())
}

#[tauri::command]
pub fn updates_set_mirror(mode: String, custom_url: String) -> Result<Value, String> {
    let clean_mode = match mode.trim() {
        "auto" | "direct" | "custom" => mode.trim().to_owned(),
        _ => "auto".to_owned(),
    };
    let clean_custom = if custom_url.trim().is_empty() {
        String::new()
    } else {
        normalize_mirror_prefix(&custom_url)
            .ok_or_else(|| "自定义镜像必须是有效的 https:// 网址".to_owned())?
    };
    if clean_mode == "custom" && clean_custom.is_empty() {
        return Err("选择自定义镜像时，请填写 https:// 镜像地址".to_owned());
    }
    let cfg = MirrorConfig {
        mode: clean_mode,
        custom_url: clean_custom,
    };
    save_mirror_config(&cfg)?;
    Ok(mirror_config_json(&cfg))
}

pub fn check_from_tray(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let updates = app.state::<Updates>();
        let _ = run_check(&app, &updates, None).await;
    });
}

pub fn install_from_tray(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let updates = app.state::<Updates>();
        let _ = run_install(&app, &updates, None).await;
    });
}

pub fn start_auto_check(app: AppHandle) {
    if !configured(&app) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        loop {
            {
                let updates = app.state::<Updates>();
                let _ = run_check(&app, &updates, None).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(4 * 60 * 60)).await;
        }
    });
}
