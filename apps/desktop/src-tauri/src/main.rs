#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{sync::Mutex, time::Duration};

use eventsource_stream::Eventsource;
use futures_util::{
    StreamExt,
    future::{AbortHandle, Abortable},
};
use reqwest::{Client, Method, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use tauri::{
    Manager, State, WebviewUrl, WebviewWindowBuilder, ipc::Channel, webview::NewWindowResponse,
};
use tauri_plugin_opener::OpenerExt;

mod browser;
mod browser_bookmarks;
mod chrome;
mod desktop;
mod file_preview;
mod local_hub_switch;
mod open_with;
mod remote;
mod terminal;
mod updates;

pub(crate) fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone)]
pub(crate) struct Hub {
    pub base: Url,
    pub token: String,
    pub host_id: String,
    pub device_id: String,
    pub generation: u64,
}

impl Hub {
    pub(crate) fn endpoint(&self, path: &str) -> Result<Url, String> {
        let url = self.base.join(path).map_err(|_| "Invalid Hub API path")?;
        if !path.starts_with("/v1/")
            || url.origin() != self.base.origin()
            || url.fragment().is_some()
        {
            return Err("Only Hub /v1/* API routes are available".into());
        }
        if url.path() == "/v1/events" {
            return Err("Use hub_events for SSE streaming".into());
        }
        Ok(url)
    }
}

fn request_timeout(method: &Method, path: &str) -> Duration {
    if method == Method::POST
        && (path.ends_with("/compact")
            || path.ends_with("/install")
            || path.ends_with("/upgrade")
            || path.ends_with("/login")
            || path.ends_with("/messages")
            || path.ends_with("/land")
            || path.ends_with("/apply")
            || path.ends_with("/self-check"))
    {
        Duration::from_secs(15 * 60)
    } else {
        Duration::from_secs(30)
    }
}

#[derive(Serialize)]
struct HubResponse {
    status: u16,
    body: String,
}

#[tauri::command]
async fn hub_request(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    remote: State<'_, remote::Remote>,
    method: String,
    path: String,
    body: Option<String>,
) -> Result<HubResponse, String> {
    let method = Method::from_bytes(method.as_bytes()).map_err(|_| "Invalid HTTP method")?;
    let hub = remote.hub().await?;
    let url = hub.endpoint(&path)?;
    let mut request = client
        .request(method.clone(), url.clone())
        .bearer_auth(&hub.token)
        .timeout(request_timeout(&method, url.path()));
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body);
    }
    let response = remote::client_headers(request)
        .send()
        .await
        .map_err(|err| err.without_url().to_string())?;
    let status = response.status().as_u16();
    if status == 401 && remote.unauthorized(&hub).await {
        desktop::refresh_tray(&app);
    }
    let body = response
        .text()
        .await
        .map_err(|err| err.without_url().to_string())?;
    Ok(HubResponse { status, body })
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StreamFrame {
    Connected,
    Event { data: String, id: String },
}

#[derive(Default)]
struct HubRelay {
    abort: Mutex<Option<AbortHandle>>,
}

#[tauri::command]
async fn hub_events(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    relay: State<'_, HubRelay>,
    remote: State<'_, remote::Remote>,
    last_id: Option<String>,
    frames: Channel<StreamFrame>,
) -> Result<(), String> {
    let (abort, registration) = AbortHandle::new_pair();
    if let Some(previous) = lock_unpoisoned(&relay.abort).replace(abort) {
        previous.abort();
    }
    let mut switch_rx = remote.subscribe_active_switch();
    let task = stream_hub_events(&app, &client, &remote, last_id, frames);
    Abortable::new(
        async move {
            tokio::select! {
                res = task => res,
                _ = switch_rx.changed() => Ok(()),
            }
        },
        registration,
    )
    .await
    .unwrap_or(Ok(()))
}

#[derive(Deserialize)]
struct DeviceEventRef {
    id: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct DeviceEventData {
    device: DeviceEventRef,
}

#[derive(Deserialize)]
struct DeviceEventEnvelope {
    data: DeviceEventData,
}

fn browser_host_events_url(base: &Url, live_only: bool) -> Result<Url, String> {
    let mut url = base.join("/v1/events").map_err(|err| err.to_string())?;
    // This relay belongs to the desktop window which installs the native browser bridge.
    url.query_pairs_mut().append_pair("browser", "true");
    if live_only {
        url.query_pairs_mut().append_pair("live", "true");
    }
    Ok(url)
}

async fn stream_hub_events(
    app: &tauri::AppHandle,
    client: &Client,
    remote: &remote::Remote,
    last_id: Option<String>,
    frames: Channel<StreamFrame>,
) -> Result<(), String> {
    let hub = remote.hub().await?;
    let url = browser_host_events_url(&hub.base, last_id.is_none())?;
    let mut request = client
        .get(url)
        .bearer_auth(&hub.token)
        .header("accept", "text/event-stream");
    if let Some(id) = last_id {
        request = request.header("last-event-id", id);
    }
    let request = remote::client_headers(request);
    let response = tokio::time::timeout(Duration::from_secs(10), request.send())
        .await
        .map_err(|_| "Timed out opening the Hub event stream")?
        .map_err(|err| err.without_url().to_string())?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED && remote.unauthorized(&hub).await {
        desktop::refresh_tray(app);
    }
    let response = response
        .error_for_status()
        .map_err(|err| err.without_url().to_string())?;
    frames
        .send(StreamFrame::Connected)
        .map_err(|err| err.to_string())?;
    let mut events = response.bytes_stream().eventsource();
    while let Some(event) = events.next().await {
        let event = event.map_err(|err| err.to_string())?;
        let mut revoked_self = false;
        if event.event == "device.revoked"
            && let Ok(env) = serde_json::from_str::<DeviceEventEnvelope>(&event.data)
            && env.data.device.id == hub.device_id
        {
            revoked_self = true;
        } else if event.event == "device.updated"
            && let Ok(env) = serde_json::from_str::<DeviceEventEnvelope>(&event.data)
            && env.data.device.id == hub.device_id
            && let Some(name) = env.data.device.name.as_deref()
        {
            remote.sync_device_meta(&hub.host_id, name).await;
        } else if event.event == "hub.changed" {
            let app_clone = app.clone();
            let client_clone = client.clone();
            let hub_clone = hub.clone();
            tauri::async_runtime::spawn(async move {
                app_clone
                    .state::<remote::Remote>()
                    .refresh_host_info(&app_clone, &client_clone, &hub_clone)
                    .await;
            });
        }
        if frames
            .send(StreamFrame::Event {
                data: event.data,
                id: event.id,
            })
            .is_err()
        {
            break;
        }
        if revoked_self {
            if remote.unauthorized(&hub).await {
                desktop::refresh_tray(app);
            }
            break;
        }
    }
    Ok(())
}

fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = match Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            eprintln!("failed to build Hub client: {err}");
            std::process::exit(1);
        }
    };
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        hub_request,
        hub_events,
        desktop::open_path,
        open_with::list_open_apps,
        desktop::write_clipboard,
        desktop::set_theme,
        desktop::window_command,
        desktop::notify,
        desktop::listen_for_notice,
        remote::connection_get,
        remote::connection_set_client_name,
        remote::connection_pair_code,
        remote::connection_switch_host,
        remote::connection_rename_host,
        remote::connection_reconnect_host,
        remote::connection_forget_host,
        remote::connection_dismiss_revoked_notice,
        local_hub_switch::local_hub_status,
        local_hub_switch::local_hub_start,
        local_hub_switch::local_hub_stop,
        local_hub_switch::local_hub_restart,
        local_hub_switch::local_hub_connect,
        terminal::terminal_start,
        terminal::terminal_stop,
        browser::browser_create,
        browser::browser_bounds,
        browser::browser_navigate,
        browser::browser_step,
        browser::browser_style,
        browser::browser_close,
        browser::browser_action,
        browser::browser_screenshot,
        browser::browser_open_external,
        browser_bookmarks::browser_bookmarks,
        file_preview::browser_file_url,
        chrome::chrome_status,
        chrome::chrome_open_extension,
        chrome::chrome_activate,
        chrome::chrome_action,
        updates::updates_get,
        updates::updates_watch,
        updates::updates_check,
        updates::updates_install,
        updates::updates_get_mirror,
        updates::updates_set_mirror,
        updates::updates_get_auto_install,
        updates::updates_set_auto_install,
        updates::updates_activity,
        updates::updates_snooze,
    ];
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desktop::show_window(app)
        }))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::SIZE
                        | tauri_plugin_window_state::StateFlags::MAXIMIZED,
                )
                .build(),
        )
        .manage(client)
        .manage(HubRelay::default())
        .manage(browser::BrowserState::default())
        .manage(terminal::TerminalRelays::default())
        .manage(desktop::Zoom::default())
        .manage(desktop::OpenCopies::default())
        .manage(desktop::NoticeListener::default())
        .manage(updates::Updates::default())
        .register_asynchronous_uri_scheme_protocol(
            "crossagents-preview",
            |context, request, reply| {
                let app = context.app_handle().clone();
                let view = context.webview_label().to_owned();
                tauri::async_runtime::spawn(async move {
                    reply.respond(file_preview::serve(app, view, request).await);
                });
            },
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
            if invoke.message.webview_ref().label() == "main" {
                commands(invoke)
            } else {
                invoke
                    .resolver
                    .reject("This browser page cannot access CrossAgents");
                true
            }
        })
        .setup(|app| {
            let app_handle = app.handle().clone();
            app.manage(remote::Remote::new(&app_handle)?);
            app.manage(file_preview::Previews::new(&app_handle)?);
            chrome::Chrome::setup(&app_handle)?;
            remote::Remote::start(&app_handle);
            tauri::async_runtime::spawn_blocking(local_hub_switch::refresh_known_local_hub_port);
            let builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("CrossAgents")
                    .inner_size(1280.0, 900.0)
                    .visible(false)
                    .disable_drag_drop_handler();
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.decorations(false);
            builder
                .on_page_load(|window, event| {
                    if event.event() == tauri::webview::PageLoadEvent::Started {
                        browser::close_all(window.app_handle());
                    }
                })
                .on_navigation(|url| {
                    #[cfg(debug_assertions)]
                    if url.scheme() == "http"
                        && url.host_str() == Some("localhost")
                        && url.port() == Some(1420)
                        && url.username().is_empty()
                        && url.password().is_none()
                    {
                        return true;
                    }
                    url.port().is_none()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && matches!(
                            (url.scheme(), url.host_str()),
                            ("http", Some("tauri.localhost")) | ("tauri", Some("localhost"))
                        )
                })
                .on_new_window(move |url, _| {
                    if matches!(url.scheme(), "http" | "https")
                        && url.username().is_empty()
                        && url.password().is_none()
                        && !matches!(
                            url.host_str(),
                            Some(
                                "tauri.localhost"
                                    | "ipc.localhost"
                                    | "crossagents-preview.localhost"
                            )
                        )
                    {
                        let _ = app_handle.opener().open_url(url.as_str(), None::<&str>);
                    }
                    NewWindowResponse::Deny
                })
                .build()?;
            desktop::install_tray(app.handle())?;
            desktop::install_notice_actions(app.handle())?;
            updates::start_auto_check(app.handle().clone());
            if !updates::take_hidden_restart(app.handle()) {
                desktop::show_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                api.prevent_close();
                let _ = window.hide();
            }
        });
    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("failed to build CrossAgents Tauri: {err}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<remote::Remote>().stop();
                updates::install_on_exit(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                desktop::show_window(app);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_endpoint_forwards_v1_paths_and_blocks_events_and_non_v1() {
        let hub = Hub {
            base: Url::parse("http://127.0.0.1:4123").unwrap(),
            token: "cad_testtoken".into(),
            host_id: "h1".into(),
            device_id: "d1".into(),
            generation: 1,
        };
        assert!(hub.endpoint("/v1/agents").is_ok());
        assert!(hub.endpoint("/v1/hub/name").is_ok());
        assert!(hub.endpoint("/v1/devices/self/name").is_ok());
        assert!(hub.endpoint("/v1/events").is_err());
        assert!(hub.endpoint("/health").is_err());
        assert!(hub.endpoint("https://evil.example/v1/agents").is_err());
    }

    #[test]
    fn desktop_browser_capability_is_declared_on_initial_and_resumed_streams() {
        let base = Url::parse("http://127.0.0.1:4123").unwrap();
        let initial = browser_host_events_url(&base, true).unwrap();
        let resumed = browser_host_events_url(&base, false).unwrap();
        assert_eq!(initial.path(), "/v1/events");
        assert_eq!(initial.query(), Some("browser=true&live=true"));
        assert_eq!(resumed.query(), Some("browser=true"));
    }

    #[test]
    fn request_timeout_extends_long_running_post_routes() {
        assert_eq!(
            request_timeout(&Method::POST, "/v1/agents/a1/compact"),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            request_timeout(&Method::POST, "/v1/agents/a1/messages"),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            request_timeout(&Method::POST, "/v1/runs/r1/land"),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            request_timeout(&Method::GET, "/v1/agents"),
            Duration::from_secs(30)
        );
    }
}
