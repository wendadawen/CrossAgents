use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use reqwest::Url;
use serde::Serialize;
use tauri::{AppHandle, Manager, State, Webview, ipc::Channel};
use tauri_plugin_updater::{Update, UpdaterExt};

mod idle;
mod mirror;

pub use idle::{install_on_exit, take_hidden_restart};
pub use mirror::{MirrorConfigView, MirrorMode};

use idle::{Activity, SNOOZE, next_check_delay, watch_idle};
use mirror::{
    MirrorConfig, apply_mirror_prefix, build_check_attempts, build_download_urls,
    load_mirror_config, mirror_config_view, normalize_mirror_prefix, save_mirror_config,
    system_proxy_url,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum UpdateState {
    Manual {
        current: String,
        reason: String,
    },
    Idle {
        current: String,
    },
    Checking {
        current: String,
    },
    Latest {
        current: String,
        checked_at: String,
    },
    Downloading {
        current: String,
        version: String,
        percent: u64,
    },
    Ready {
        current: String,
        version: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        permission_needed: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        auto_install: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        restart_in: Option<u64>,
    },
    Installing {
        current: String,
        version: String,
    },
    Error {
        current: String,
        message: String,
        checked_at: String,
    },
}

#[derive(Default)]
pub struct Updates {
    current: Mutex<Option<UpdateState>>,
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    install_failed: AtomicBool,
    watcher: Mutex<Option<Channel<UpdateState>>>,
    operation: tokio::sync::Mutex<()>,
    /// Serializes read-modify-write of `updater.json` across concurrent setters.
    config: tokio::sync::Mutex<()>,
    activity: Mutex<Activity>,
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

fn state(app: &AppHandle, updates: &Updates) -> UpdateState {
    let version = app.package_info().version.to_string();
    if !configured(app) {
        return UpdateState::Manual {
            current: version,
            reason: "此预览版使用手动更新".to_owned(),
        };
    }
    crate::lock_unpoisoned(&updates.current)
        .clone()
        .unwrap_or(UpdateState::Idle { current: version })
}

pub fn current_state(app: &AppHandle) -> UpdateState {
    state(app, &app.state::<Updates>())
}

fn publish(
    app: &AppHandle,
    updates: &Updates,
    events: Option<&Channel<UpdateState>>,
    value: UpdateState,
) -> UpdateState {
    *crate::lock_unpoisoned(&updates.current) = Some(value.clone());
    let has_watcher = {
        let watcher = crate::lock_unpoisoned(&updates.watcher);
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
pub fn updates_get(app: AppHandle, updates: State<'_, Updates>) -> UpdateState {
    state(&app, &updates)
}

#[tauri::command]
pub fn updates_watch(
    webview: Webview,
    app: AppHandle,
    updates: State<'_, Updates>,
    events: Channel<UpdateState>,
) {
    if webview.label() == "main" {
        let current = state(&app, &updates);
        let _ = events.send(current);
        *crate::lock_unpoisoned(&updates.watcher) = Some(events);
    }
}

async fn run_check(
    app: &AppHandle,
    updates: &Updates,
    events: Option<&Channel<UpdateState>>,
) -> UpdateState {
    if !configured(app) {
        return state(app, updates);
    }
    let Ok(_operation) = updates.operation.try_lock() else {
        return state(app, updates);
    };
    let current = app.package_info().version.to_string();
    let is_ready_state = matches!(
        crate::lock_unpoisoned(&updates.current).as_ref(),
        Some(UpdateState::Ready { .. })
    );
    // The guard is scoped so it is never held across an await.
    let cached_version = {
        let mut ready = crate::lock_unpoisoned(&updates.ready);
        let keep_cached = is_ready_state || updates.install_failed.swap(false, Ordering::Relaxed);
        let version = keep_cached
            .then(|| ready.as_ref().map(|(update, _)| update.version.clone()))
            .flatten();
        if version.is_none() {
            *ready = None;
        }
        version
    };
    if let Some(version) = cached_version {
        let auto_install = load_mirror_config(app).await.auto_install;
        return publish(
            app,
            updates,
            events,
            UpdateState::Ready {
                current,
                version,
                permission_needed: None,
                auto_install: Some(auto_install),
                restart_in: None,
            },
        );
    }
    publish(
        app,
        updates,
        events,
        UpdateState::Checking {
            current: current.clone(),
        },
    );
    let result = async {
        let proxy = tauri::async_runtime::spawn_blocking(system_proxy_url)
            .await
            .ok()
            .flatten();
        let mirror_cfg = load_mirror_config(app).await;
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
            return Ok(UpdateState::Latest {
                current: current.clone(),
                checked_at: now(),
            });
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
                UpdateState::Downloading {
                    current: current.clone(),
                    version: version.clone(),
                    percent: 0,
                },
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
                                    UpdateState::Downloading {
                                        current: current.clone(),
                                        version: version.clone(),
                                        percent,
                                    },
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
        *crate::lock_unpoisoned(&updates.ready) = Some((update, bytes));
        Ok::<_, String>(UpdateState::Ready {
            current: current.clone(),
            version,
            permission_needed: None,
            auto_install: Some(mirror_cfg.auto_install),
            restart_in: None,
        })
    }
    .await;
    let next = result.unwrap_or_else(|message| UpdateState::Error {
        current,
        message,
        checked_at: now(),
    });
    publish(app, updates, events, next)
}

async fn run_install(
    app: &AppHandle,
    updates: &Updates,
    events: Option<&Channel<UpdateState>>,
) -> Result<(), String> {
    let _operation = updates
        .operation
        .try_lock()
        .map_err(|_| "正在处理另一个更新")?;
    let (update, bytes) = crate::lock_unpoisoned(&updates.ready)
        .take()
        .ok_or("还没有下载可安装的更新")?;
    let current = app.package_info().version.to_string();
    let version = update.version.clone();
    publish(
        app,
        updates,
        events,
        UpdateState::Installing {
            current: current.clone(),
            version,
        },
    );
    let (res, update, bytes) = tauri::async_runtime::spawn_blocking(move || {
        let res = update.install(&bytes);
        (res, update, bytes)
    })
    .await
    .map_err(|err| err.to_string())?;
    if let Err(error) = res {
        updates.install_failed.store(true, Ordering::Relaxed);
        *crate::lock_unpoisoned(&updates.ready) = Some((update, bytes));
        publish(
            app,
            updates,
            events,
            UpdateState::Error {
                current,
                message: error.to_string(),
                checked_at: now(),
            },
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
    events: Channel<UpdateState>,
) -> Result<UpdateState, String> {
    Ok(run_check(&app, &updates, Some(&events)).await)
}

#[tauri::command]
pub async fn updates_install(
    app: AppHandle,
    updates: State<'_, Updates>,
    events: Channel<UpdateState>,
) -> Result<(), String> {
    run_install(&app, &updates, Some(&events)).await
}

#[tauri::command]
pub async fn updates_get_mirror(app: AppHandle) -> MirrorConfigView {
    mirror_config_view(&load_mirror_config(&app).await)
}

/// `mode` is parsed strictly by the IPC layer: an unknown value is rejected, never coerced.
#[tauri::command]
pub async fn updates_set_mirror(
    app: AppHandle,
    updates: State<'_, Updates>,
    mode: MirrorMode,
    custom_url: String,
) -> Result<MirrorConfigView, String> {
    let clean_custom = if custom_url.trim().is_empty() {
        String::new()
    } else {
        normalize_mirror_prefix(&custom_url)
            .ok_or_else(|| "自定义镜像必须是有效的 https:// 网址".to_owned())?
    };
    if mode == MirrorMode::Custom && clean_custom.is_empty() {
        return Err("选择自定义镜像时，请填写 https:// 镜像地址".to_owned());
    }
    let _guard = updates.config.lock().await;
    let cfg = MirrorConfig {
        mode,
        custom_url: clean_custom,
        auto_install: load_mirror_config(&app).await.auto_install,
    };
    save_mirror_config(&app, &cfg).await?;
    Ok(mirror_config_view(&cfg))
}

#[tauri::command]
pub async fn updates_get_auto_install(app: AppHandle) -> bool {
    load_mirror_config(&app).await.auto_install
}

#[tauri::command]
pub async fn updates_set_auto_install(
    app: AppHandle,
    updates: State<'_, Updates>,
    enabled: bool,
) -> Result<bool, String> {
    {
        let _guard = updates.config.lock().await;
        let mut cfg = load_mirror_config(&app).await;
        cfg.auto_install = enabled;
        save_mirror_config(&app, &cfg).await?;
    }
    // A countdown already on screen stops when the switch goes off; the banner follows the state.
    if let UpdateState::Ready {
        current,
        version,
        permission_needed,
        ..
    } = state(&app, &updates)
    {
        crate::lock_unpoisoned(&updates.activity).countdown_from = None;
        publish(
            &app,
            &updates,
            None,
            UpdateState::Ready {
                current,
                version,
                permission_needed,
                auto_install: Some(enabled),
                restart_in: None,
            },
        );
    }
    Ok(enabled)
}

/// The page saw the person do something (`input`), or only its `hold` changed: a draft that
/// could not be kept in storage, which a restart would lose. Neither ever leaves the machine.
#[tauri::command]
pub fn updates_activity(updates: State<'_, Updates>, input: bool, hold: bool) {
    let mut activity = crate::lock_unpoisoned(&updates.activity);
    activity.hold = hold;
    if input {
        activity.last_input = Some(Instant::now());
    }
}

/// 「稍后」 on the restart notice: no automatic restart for a while. Quitting still installs.
#[tauri::command]
pub fn updates_snooze(app: AppHandle, updates: State<'_, Updates>) {
    {
        let mut activity = crate::lock_unpoisoned(&updates.activity);
        activity.snoozed_until = Some(Instant::now() + SNOOZE);
        activity.countdown_from = None;
    }
    if let UpdateState::Ready {
        current,
        version,
        permission_needed,
        auto_install,
        restart_in: Some(_),
    } = state(&app, &updates)
    {
        publish(
            &app,
            &updates,
            None,
            UpdateState::Ready {
                current,
                version,
                permission_needed,
                auto_install,
                restart_in: None,
            },
        );
    }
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
    let checker = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        let mut failures = 0_u32;
        loop {
            let next = {
                let updates = checker.state::<Updates>();
                run_check(&checker, &updates, None).await
            };
            match next {
                UpdateState::Error { .. } => failures = failures.saturating_add(1),
                // `checking`/`downloading`/`installing`: another check (the tray, the page) holds the lock.
                UpdateState::Checking { .. }
                | UpdateState::Downloading { .. }
                | UpdateState::Installing { .. } => {}
                _ => failures = 0,
            }
            tokio::time::sleep(next_check_delay(failures)).await;
        }
    });
    tauri::async_runtime::spawn(watch_idle(app));
}

#[cfg(test)]
mod tests;
