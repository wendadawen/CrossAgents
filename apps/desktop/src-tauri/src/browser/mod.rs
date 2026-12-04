use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::file_preview::{Previews, is_preview, same_preview};
use crate::remote::Remote;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, State, Webview, WebviewUrl, Window,
    ipc::Channel,
    webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder},
};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

#[cfg(any(windows, target_os = "macos"))]
mod capture;
mod types;

pub use types::{Action, Bounds, BrowserActionResult, OkReply, ScreenshotReply};

#[derive(Clone, Debug, PartialEq, Eq)]
struct TabOwner {
    host_id: String,
}

#[derive(Debug, PartialEq, Eq)]
enum TabAuthError {
    NoActiveHost,
    NotFound,
    HostMismatch,
}

impl TabAuthError {
    fn message(&self) -> &'static str {
        match self {
            Self::NoActiveHost => "尚未连接任何 Hub",
            Self::NotFound => "浏览器标签已关闭",
            Self::HostMismatch => "跨 Hub 的浏览器操作已拒绝：标签属于其他 Hub",
        }
    }
}

#[derive(Default)]
struct TabRegistry {
    tabs: HashMap<Uuid, TabOwner>,
}

impl TabRegistry {
    fn sync_active_host(&mut self, active_host: Option<&str>) -> Vec<Uuid> {
        let active = active_host.filter(|host| !host.is_empty());
        let stale: Vec<Uuid> = self
            .tabs
            .iter()
            .filter_map(|(&id, owner)| (Some(owner.host_id.as_str()) != active).then_some(id))
            .collect();
        for id in &stale {
            self.tabs.remove(id);
        }
        stale
    }

    fn bind_tab(&mut self, id: Uuid, active_host: Option<&str>) -> Result<String, &'static str> {
        let host_id = active_host
            .filter(|host| !host.is_empty())
            .ok_or("尚未连接任何 Hub")?;
        if self.tabs.contains_key(&id) {
            return Err("浏览器标签已存在");
        }
        self.tabs.insert(
            id,
            TabOwner {
                host_id: host_id.to_owned(),
            },
        );
        Ok(host_id.to_owned())
    }

    fn authorize_tab(
        &mut self,
        id: Uuid,
        active_host: Option<&str>,
    ) -> Result<TabOwner, TabAuthError> {
        let Some(host_id) = active_host.filter(|host| !host.is_empty()) else {
            self.tabs.remove(&id);
            return Err(TabAuthError::NoActiveHost);
        };
        let Some(owner) = self.tabs.get(&id).cloned() else {
            return Err(TabAuthError::NotFound);
        };
        if owner.host_id != host_id {
            self.tabs.remove(&id);
            return Err(TabAuthError::HostMismatch);
        }
        Ok(owner)
    }

    fn remove_tab(&mut self, id: Uuid) {
        self.tabs.remove(&id);
    }

    fn drain_all(&mut self) -> Vec<Uuid> {
        self.tabs.drain().map(|(id, _)| id).collect()
    }
}

#[derive(Default)]
pub struct BrowserState {
    registry: Mutex<TabRegistry>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    Started { url: String },
    Finished { url: String },
    Title { title: String },
    Open { url: String },
}

fn label(id: Uuid) -> String {
    format!("browser-{id}")
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim_end_matches('.').to_ascii_lowercase();
    let bare = clean
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&clean);
    if bare == "localhost" {
        return true;
    }
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6
                        .to_ipv4_mapped()
                        .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
            }
        };
    }
    false
}

pub(crate) fn is_internal_host(host: &str, port: Option<u16>, hub_ports: &[u16]) -> bool {
    let clean = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(
        clean.as_str(),
        "tauri.localhost" | "ipc.localhost" | "crossagents-preview.localhost"
    ) {
        return true;
    }
    let Some(port) = port else {
        return false;
    };
    let blocked_port = matches!(port, 7422 | 1420) || hub_ports.contains(&port);
    blocked_port && is_loopback_host(&clean)
}

pub(crate) fn internal_ports(app: &AppHandle) -> Vec<u16> {
    let mut ports = app
        .try_state::<Remote>()
        .map(|remote| remote.internal_hub_ports())
        .unwrap_or_default();
    if let Some(port) = crate::local_hub_switch::known_local_hub_port()
        && !ports.contains(&port)
    {
        ports.push(port);
    }
    ports
}

fn allowed(url: &Url, hub_ports: &[u16]) -> bool {
    url.as_str() == "about:blank"
        || (matches!(url.scheme(), "http" | "https")
            && url
                .host_str()
                .is_some_and(|host| !is_internal_host(host, url.port_or_known_default(), hub_ports))
            && url.username().is_empty()
            && url.password().is_none())
}

fn parse(url: &str, hub_ports: &[u16]) -> Result<Url, String> {
    Url::parse(url)
        .ok()
        .filter(|url| allowed(url, hub_ports) || is_preview(url))
        .ok_or_else(|| "浏览器仅能打开 HTTP 或 HTTPS 地址".into())
}

fn tab(app: &AppHandle, id: Uuid) -> Result<Webview, String> {
    app.get_webview(&label(id))
        .ok_or_else(|| "浏览器标签已关闭".into())
}

fn close_ids(app: &AppHandle, ids: &[Uuid]) {
    if ids.is_empty() {
        return;
    }
    let previews = app.state::<Previews>();
    for &id in ids {
        let view_label = label(id);
        previews.unbind(&view_label);
        if let Some(view) = app.get_webview(&view_label) {
            let _ = view.hide();
            let _ = view.close();
        }
    }
}

pub(crate) fn reconcile_active_host(app: &AppHandle, active_host: Option<&str>) {
    let Some(state) = app.try_state::<BrowserState>() else {
        return;
    };
    let stale = {
        let mut registry = crate::lock_unpoisoned(&state.registry);
        let active = app.state::<Remote>().active_host_id();
        if active.as_deref() != active_host {
            return;
        }
        registry.sync_active_host(active.as_deref())
    };
    close_ids(app, &stale);
}

fn ensure_active_host(remote: &Remote, expected_host: &str) -> Result<(), String> {
    if remote.active_host_id().as_deref() == Some(expected_host) {
        Ok(())
    } else {
        Err("Hub 已切换，浏览器操作已取消".into())
    }
}

fn owned_tab_with_host(
    app: &AppHandle,
    remote: &Remote,
    state: &BrowserState,
    id: Uuid,
) -> Result<(Webview, String), String> {
    let auth = {
        let mut registry = crate::lock_unpoisoned(&state.registry);
        let active = remote.active_host_id();
        registry.authorize_tab(id, active.as_deref())
    };
    match auth {
        Ok(owner) => Ok((tab(app, id)?, owner.host_id)),
        Err(err) => {
            if matches!(err, TabAuthError::HostMismatch | TabAuthError::NoActiveHost) {
                close_ids(app, &[id]);
            }
            Err(err.message().to_owned())
        }
    }
}

fn tab_host_still_active(app: &AppHandle, id: Uuid, expected_host: &str) -> bool {
    if app.state::<Remote>().active_host_id().as_deref() != Some(expected_host) {
        return false;
    }
    app.try_state::<BrowserState>().is_some_and(|state| {
        crate::lock_unpoisoned(&state.registry)
            .tabs
            .get(&id)
            .is_some_and(|owner| owner.host_id == expected_host)
    })
}

#[tauri::command]
pub async fn browser_create(
    app: AppHandle,
    window: Window,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    host_id: String,
    url: String,
    events: Channel<Event>,
) -> Result<(), String> {
    let hub_ports = internal_ports(&app);
    let url = parse(&url, &hub_ports)?;
    if window.label() != "main" {
        return Err("浏览器只能从 CrossAgents 主窗口打开".into());
    }
    ensure_active_host(&remote, &host_id)?;
    if app.get_webview(&label(id)).is_some() {
        return Err("浏览器标签已存在".into());
    }
    #[cfg(windows)]
    let data_directory = app
        .path()
        .app_data_dir()
        .map_err(|err| err.to_string())?
        .join("browser");
    let states = events.clone();
    let titles = events.clone();
    let view_label = label(id);
    let previews = app.state::<Previews>();
    let preview = is_preview(&url);
    let workspace = if preview {
        Some(remote.workspace_key().ok_or("工作区不可用")?)
    } else {
        None
    };
    {
        let mut registry = crate::lock_unpoisoned(&state.registry);
        ensure_active_host(&remote, &host_id)?;
        registry.bind_tab(id, Some(&host_id)).map_err(str::to_owned)?;
    }
    if let Some(workspace) = workspace {
        if let Err(err) = previews.bind(&view_label, &url, &workspace) {
            crate::lock_unpoisoned(&state.registry).remove_tab(id);
            return Err(err);
        }
    }
    let initial = url.clone();
    let app_nav = app.clone();
    let nav_host = host_id.clone();
    let app_open = app.clone();
    let open_host = host_id.clone();
    let builder = WebviewBuilder::new(&view_label, WebviewUrl::External(url))
        .initialization_script(include_str!("../browser_console.js"))
        .on_navigation(move |url| {
            tab_host_still_active(&app_nav, id, &nav_host)
                && if preview {
                    same_preview(&initial, url)
                } else {
                    allowed(url, &internal_ports(&app_nav))
                }
        })
        .on_new_window(move |url, _| {
            if tab_host_still_active(&app_open, id, &open_host)
                && allowed(&url, &internal_ports(&app_open))
            {
                let _ = events.send(Event::Open { url: url.into() });
            }
            NewWindowResponse::Deny
        })
        .on_page_load(move |_, event| {
            let url = event.url().as_str().to_owned();
            let _ = states.send(match event.event() {
                PageLoadEvent::Started => Event::Started { url },
                PageLoadEvent::Finished => Event::Finished { url },
            });
        })
        .on_document_title_changed(move |_, title| {
            let _ = titles.send(Event::Title { title });
        });
    #[cfg(windows)]
    let builder = builder.data_directory(data_directory);
    #[cfg(target_os = "macos")]
    let builder = builder.data_store_identifier(*b"CrossAgentsWeb01");
    let webview = match window.add_child(
        builder,
        LogicalPosition::new(-2000.0, -2000.0),
        LogicalSize::new(1024.0, 768.0),
    ) {
        Ok(webview) => webview,
        Err(err) => {
            crate::lock_unpoisoned(&state.registry).remove_tab(id);
            previews.unbind(&view_label);
            return Err(err.to_string());
        }
    };
    if let Err(err) = webview.hide() {
        crate::lock_unpoisoned(&state.registry).remove_tab(id);
        previews.unbind(&view_label);
        let _ = webview.close();
        return Err(err.to_string());
    }
    if !tab_host_still_active(&app, id, &host_id) {
        crate::lock_unpoisoned(&state.registry).remove_tab(id);
        previews.unbind(&view_label);
        let _ = webview.close();
        return Err("Hub 已切换，浏览器操作已取消".into());
    }
    Ok(())
}

#[tauri::command]
pub fn browser_bounds(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    bounds: Option<Bounds>,
) -> Result<(), String> {
    let (tab, _) = owned_tab_with_host(&app, &remote, &state, id)?;
    let result = if let Some(bounds) = bounds {
        if ![bounds.x, bounds.y, bounds.width, bounds.height]
            .into_iter()
            .all(|value| value.is_finite() && (0.0..=16000.0).contains(&value))
        {
            return Err("浏览器布局无效".into());
        }
        tab.set_position(LogicalPosition::new(bounds.x, bounds.y))
            .and_then(|()| tab.set_size(LogicalSize::new(bounds.width, bounds.height)))
            .and_then(|()| tab.show())
    } else {
        tab.hide()
    };
    result.map_err(|err| err.to_string())
}

#[tauri::command]
pub fn browser_navigate(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    url: String,
) -> Result<(), String> {
    let (view, _) = owned_tab_with_host(&app, &remote, &state, id)?;
    let next = parse(&url, &internal_ports(&app))?;
    let current = view.url().map_err(|err| err.to_string())?;
    if (is_preview(&next) || is_preview(&current)) && !same_preview(&current, &next) {
        return Err("请在新标签页打开其他地址".into());
    }
    view.navigate(next).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn browser_step(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    action: String,
) -> Result<(), String> {
    let script = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        "stop" => "window.stop()",
        _ => return Err("未知的浏览器操作".into()),
    };
    owned_tab_with_host(&app, &remote, &state, id)?
        .0
        .eval(script)
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub fn browser_style(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    css: String,
) -> Result<(), String> {
    let css = serde_json::to_string(&css).map_err(|err| err.to_string())?;
    owned_tab_with_host(&app, &remote, &state, id)?
        .0
        .eval(format!("(() => {{ const style = document.createElement('style'); style.textContent = {css}; document.head?.append(style); }})()"))
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub fn browser_open_external(
    app: AppHandle,
    remote: State<'_, Remote>,
    url: String,
) -> Result<OkReply, String> {
    remote.active_host_id().ok_or("尚未连接任何 Hub")?;
    let hub_ports = internal_ports(&app);
    let parsed = Url::parse(url.trim())
        .ok()
        .filter(|parsed| matches!(parsed.scheme(), "http" | "https") && allowed(parsed, &hub_ports))
        .ok_or_else(|| "只允许在外部浏览器打开 http 或 https 链接".to_owned())?;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|err| err.to_string())?;
    Ok(OkReply { ok: true })
}

#[tauri::command]
pub fn browser_close(
    app: AppHandle,
    state: State<'_, BrowserState>,
    id: Uuid,
) -> Result<(), String> {
    crate::lock_unpoisoned(&state.registry).remove_tab(id);
    app.state::<Previews>().unbind(&label(id));
    if let Some(tab) = app.get_webview(&label(id)) {
        let _ = tab.hide();
        tab.close().map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub fn close_all(app: &AppHandle) {
    if let Some(state) = app.try_state::<BrowserState>() {
        let ids = crate::lock_unpoisoned(&state.registry).drain_all();
        close_ids(app, &ids);
    }
    for (label, view) in app.webviews() {
        if label.starts_with("browser-") {
            app.state::<Previews>().unbind(&label);
            let _ = view.close();
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PageEvalOutput {
    Error { error: String },
    Ok(BrowserActionResult),
}

pub(crate) fn parse_page_eval_output(raw: &str) -> Result<BrowserActionResult, String> {
    let parsed: Option<PageEvalOutput> =
        serde_json::from_str(raw).map_err(|_| "浏览器返回了无效的结果".to_owned())?;
    match parsed {
        Some(PageEvalOutput::Error { error }) => Err(error),
        Some(PageEvalOutput::Ok(result)) => Ok(result),
        None => Err("浏览器页面没有返回结果".into()),
    }
}

#[tauri::command]
pub async fn browser_action(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
    action: Action,
) -> Result<BrowserActionResult, String> {
    let (tab, expected_host) = owned_tab_with_host(&app, &remote, &state, id)?;
    let hub_ports = internal_ports(&app);
    if !tab
        .url()
        .as_ref()
        .is_ok_and(|url| allowed(url, &hub_ports) || is_preview(url))
    {
        return Err("浏览器页面不可用".into());
    }
    let action = serde_json::to_string(&action).map_err(|err| err.to_string())?;
    let source = format!("({})({action})", include_str!("../browser_page.js"));
    let (send, receive) = tokio::sync::oneshot::channel();
    let send = Mutex::new(Some(send));
    tab.eval_with_callback(source, move |raw| {
        if let Some(send) = crate::lock_unpoisoned(&send).take() {
            let _ = send.send(raw);
        }
    })
    .map_err(|err| err.to_string())?;
    let raw = tokio::time::timeout(Duration::from_secs(8), receive)
        .await
        .map_err(|_| "浏览器页面没有回应".to_owned())?
        .map_err(|err| err.to_string())?;
    if !tab_host_still_active(&app, id, &expected_host) {
        return Err("浏览器标签已关闭".into());
    }
    parse_page_eval_output(&raw)
}

#[tauri::command]
pub async fn browser_screenshot(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: Uuid,
) -> Result<ScreenshotReply, String> {
    let (tab, expected_host) = owned_tab_with_host(&app, &remote, &state, id)?;
    #[cfg(any(windows, target_os = "macos"))]
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        #[cfg(windows)]
        let bytes = capture::capture_windows(tab).await?;
        #[cfg(target_os = "macos")]
        let bytes = capture::capture_macos(tab).await?;
        if !tab_host_still_active(&app, id, &expected_host) {
            return Err("浏览器标签已关闭".into());
        }
        Ok(ScreenshotReply {
            base64: STANDARD.encode(bytes),
            mime: "image/png".to_owned(),
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (tab, expected_host);
        Err("这个平台的浏览器截图还未接入".into())
    }
}

#[cfg(test)]
mod tests;
