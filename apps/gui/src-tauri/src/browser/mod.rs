use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::file_preview::{Previews, is_preview, same_preview};
use crate::remote::Remote;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, State, Webview, WebviewUrl, Window,
    ipc::Channel,
    webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder},
};
use tauri_plugin_opener::OpenerExt;

#[cfg(any(windows, target_os = "macos"))]
mod capture;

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
            Self::NoActiveHost => "尚未连接任何主机",
            Self::NotFound => "浏览器标签已关闭",
            Self::HostMismatch => "跨主机浏览器操作已拒绝：标签属于其他主机",
        }
    }
}

#[derive(Default)]
struct TabRegistry {
    tabs: HashMap<u32, TabOwner>,
}

impl TabRegistry {
    fn sync_active_host(&mut self, active_host: Option<&str>) -> Vec<u32> {
        let active = active_host.filter(|host| !host.is_empty());
        let stale: Vec<u32> = self
            .tabs
            .iter()
            .filter_map(|(&id, owner)| (Some(owner.host_id.as_str()) != active).then_some(id))
            .collect();
        for id in &stale {
            self.tabs.remove(id);
        }
        stale
    }

    fn bind_tab(&mut self, id: u32, active_host: Option<&str>) -> Result<String, &'static str> {
        let host_id = active_host
            .filter(|host| !host.is_empty())
            .ok_or("尚未连接任何主机")?;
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
        id: u32,
        active_host: Option<&str>,
    ) -> Result<TabOwner, TabAuthError> {
        let Some(host_id) = active_host.filter(|host| !host.is_empty()) else {
            self.tabs.clear();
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

    fn remove_tab(&mut self, id: u32) {
        self.tabs.remove(&id);
    }

    fn drain_all(&mut self) -> Vec<u32> {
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

fn label(id: u32) -> String {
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

fn tab(app: &AppHandle, id: u32) -> Result<Webview, String> {
    app.get_webview(&label(id))
        .ok_or_else(|| "浏览器标签已关闭".into())
}

fn close_ids(app: &AppHandle, ids: &[u32]) {
    if ids.is_empty() {
        return;
    }
    let previews = app.state::<Previews>();
    for &id in ids {
        let view_label = label(id);
        previews.unbind(&view_label);
        if let Some(view) = app.get_webview(&view_label) {
            let _ = view.close();
        }
    }
}

pub(crate) fn reconcile_active_host(app: &AppHandle, active_host: Option<&str>) {
    let Some(state) = app.try_state::<BrowserState>() else {
        return;
    };
    let stale = state
        .registry
        .lock()
        .expect("browser state")
        .sync_active_host(active_host);
    close_ids(app, &stale);
}

fn ensure_active_host(remote: &Remote, expected_host: &str) -> Result<(), String> {
    if remote.active_host_id().as_deref() == Some(expected_host) {
        Ok(())
    } else {
        Err("主机已切换，浏览器操作已取消".into())
    }
}

fn owned_tab_with_host(
    app: &AppHandle,
    remote: &Remote,
    state: &BrowserState,
    id: u32,
) -> Result<(Webview, String), String> {
    let active = remote.active_host_id();
    let (auth, stale) = {
        let mut registry = state.registry.lock().expect("browser state");
        let auth = registry.authorize_tab(id, active.as_deref());
        let stale = registry.sync_active_host(active.as_deref());
        (auth, stale)
    };
    close_ids(app, &stale);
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

fn tab_host_still_active(app: &AppHandle, id: u32, expected_host: &str) -> bool {
    if app.state::<Remote>().active_host_id().as_deref() != Some(expected_host) {
        return false;
    }
    app.try_state::<BrowserState>().is_some_and(|state| {
        state
            .registry
            .lock()
            .expect("browser state")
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
    id: u32,
    url: String,
    events: Channel<Event>,
) -> Result<(), String> {
    let hub_ports = internal_ports(&app);
    let url = parse(&url, &hub_ports)?;
    if window.label() != "main" {
        return Err("浏览器只能从 CrossAgents 主窗口打开".into());
    }
    let host_id = remote.active_host_id().ok_or("尚未连接任何主机")?;
    reconcile_active_host(&app, Some(&host_id));
    {
        state
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove_tab(id);
    }
    if let Some(existing) = app.get_webview(&label(id)) {
        existing.close().map_err(|err| err.to_string())?;
    }
    let states = events.clone();
    let titles = events.clone();
    let view_label = label(id);
    let previews = app.state::<Previews>();
    previews.unbind(&view_label);
    let preview = is_preview(&url);
    if preview {
        let workspace = remote.workspace_key().ok_or("工作区不可用")?;
        previews.bind(&view_label, &url, &workspace)?;
    }
    {
        state
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bind_tab(id, Some(&host_id))
            .map_err(str::to_owned)?;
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
    let builder = builder.data_directory(
        app.path()
            .app_data_dir()
            .map_err(|err| err.to_string())?
            .join("browser"),
    );
    #[cfg(target_os = "macos")]
    let builder = builder.data_store_identifier(*b"CrossAgentsWeb01");
    let webview = match window.add_child(
        builder,
        LogicalPosition::new(-2000.0, -2000.0),
        LogicalSize::new(1024.0, 768.0),
    ) {
        Ok(webview) => webview,
        Err(err) => {
            state.registry.lock().expect("browser state").remove_tab(id);
            previews.unbind(&view_label);
            return Err(err.to_string());
        }
    };
    if let Err(err) = webview.hide() {
        state.registry.lock().expect("browser state").remove_tab(id);
        previews.unbind(&view_label);
        let _ = webview.close();
        return Err(err.to_string());
    }
    if let Err(err) = ensure_active_host(&remote, &host_id) {
        state.registry.lock().expect("browser state").remove_tab(id);
        previews.unbind(&view_label);
        let _ = webview.close();
        return Err(err);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[tauri::command]
pub fn browser_bounds(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: u32,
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
    id: u32,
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
    id: u32,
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
    id: u32,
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
) -> Result<Value, String> {
    remote.active_host_id().ok_or("尚未连接任何主机")?;
    let hub_ports = internal_ports(&app);
    let parsed = Url::parse(url.trim())
        .ok()
        .filter(|parsed| matches!(parsed.scheme(), "http" | "https") && allowed(parsed, &hub_ports))
        .ok_or_else(|| "只允许在外部浏览器打开 http 或 https 链接".to_owned())?;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|err| err.to_string())?;
    Ok(serde_json::json!({ "ok": true }))
}

#[tauri::command]
pub fn browser_close(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: u32,
) -> Result<(), String> {
    let active = remote.active_host_id();
    let stale = {
        let mut registry = state.registry.lock().expect("browser state");
        registry.remove_tab(id);
        registry.sync_active_host(active.as_deref())
    };
    close_ids(&app, &stale);
    app.state::<Previews>().unbind(&label(id));
    if let Some(tab) = app.get_webview(&label(id)) {
        tab.close().map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub fn close_all(app: &AppHandle) {
    if let Some(state) = app.try_state::<BrowserState>() {
        let ids = state.registry.lock().expect("browser state").drain_all();
        close_ids(app, &ids);
    }
    for (label, view) in app.webviews() {
        if label.starts_with("browser-") {
            app.state::<Previews>().unbind(&label);
            let _ = view.close();
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    Snapshot {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        max_chars: Option<u32>,
    },
    Console,
    Click {
        reference: u32,
    },
    Type {
        reference: u32,
        text: String,
        submit: bool,
        #[serde(default = "default_true")]
        clear: bool,
    },
    Select {
        reference: u32,
        value: String,
    },
    Press {
        key: String,
    },
    Scroll {
        dy: f64,
        #[serde(default)]
        reference: Option<u32>,
    },
    Probe {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        text_gone: Option<String>,
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        url: Option<String>,
    },
}

#[tauri::command]
pub async fn browser_action(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: u32,
    action: Action,
) -> Result<Value, String> {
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
        if let Some(send) = send.lock().expect("browser evaluation").take() {
            let _ = send.send(raw);
        }
    })
    .map_err(|err| err.to_string())?;
    let raw = tokio::time::timeout(Duration::from_secs(8), receive)
        .await
        .map_err(|_| "浏览器页面没有回应".to_owned())?
        .map_err(|err| err.to_string())?;
    ensure_active_host(&remote, &expected_host)?;
    let result: Value =
        serde_json::from_str(&raw).map_err(|_| "浏览器返回了无效的结果".to_owned())?;
    if let Some(error) = result["error"].as_str() {
        return Err(error.to_owned());
    }
    if result.is_null() {
        return Err("浏览器页面没有返回结果".into());
    }
    Ok(result)
}

#[tauri::command]
pub async fn browser_screenshot(
    app: AppHandle,
    remote: State<'_, Remote>,
    state: State<'_, BrowserState>,
    id: u32,
) -> Result<Value, String> {
    let (tab, expected_host) = owned_tab_with_host(&app, &remote, &state, id)?;
    #[cfg(any(windows, target_os = "macos"))]
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        #[cfg(windows)]
        let bytes = capture::capture_windows(tab).await?;
        #[cfg(target_os = "macos")]
        let bytes = capture::capture_macos(tab).await?;
        ensure_active_host(&remote, &expected_host)?;
        Ok(serde_json::json!({ "base64": STANDARD.encode(bytes), "mime": "image/png" }))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (tab, expected_host);
        Err("这个平台的浏览器截图还未接入".into())
    }
}

#[cfg(test)]
mod tests;
