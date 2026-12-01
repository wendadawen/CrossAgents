#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, sync::Mutex, time::Duration};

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
mod remote;
mod routes;
#[cfg(feature = "bundled-hub")]
mod startup;
mod terminal;
mod updates;

struct Hub {
    base: Url,
    token: String,
    remote_host_id: Option<String>,
    remote_generation: Option<u64>,
}

#[derive(Deserialize)]
struct HubFile {
    port: u16,
}

pub(crate) fn hub_home() -> Result<PathBuf, String> {
    std::env::var_os("CROSSAGENTS_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".crossagents")))
        .ok_or_else(|| "Cannot determine the CrossAgents home directory".into())
}

impl Hub {
    async fn discover() -> Result<Self, String> {
        let home = hub_home()?;
        let file = tauri::async_runtime::spawn_blocking(move || {
            let hub = std::fs::read(home.join("hub.json"))
                .map_err(|_| "Local Hub is unavailable. Start it with `crossagents hub start`.")?;
            let token = std::fs::read_to_string(home.join("token"))
                .map_err(|_| "Cannot read the local Hub token")?;
            let hub: HubFile =
                serde_json::from_slice(&hub).map_err(|_| "Cannot read the local Hub port")?;
            let base = Url::parse(&format!("http://127.0.0.1:{}", hub.port))
                .map_err(|_| "Invalid local Hub port")?;
            if token.trim().is_empty() {
                return Err("The local Hub token is empty");
            }
            Ok(Self {
                base,
                token: token.trim().into(),
                remote_host_id: None,
                remote_generation: None,
            })
        })
        .await
        .map_err(|_| "Cannot read the local Hub configuration")?;
        file.map_err(str::to_owned)
    }

    fn endpoint(&self, method: &Method, path: &str) -> Result<Url, String> {
        let url = self.base.join(path).map_err(|_| "Invalid Hub API path")?;
        if !path.starts_with("/v1/")
            || url.origin() != self.base.origin()
            || url.fragment().is_some()
        {
            return Err("Only local Hub API routes are available".into());
        }
        if !routes::allowed(method, url.path()) {
            return Err("桌面端没有放行这个操作".into());
        }
        Ok(url)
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
    let url = hub.endpoint(&method, &path)?;
    let mut request = client
        .request(method.clone(), url.clone())
        .bearer_auth(&hub.token)
        .timeout(routes::timeout(&method, url.path()));
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body);
    }
    let response = remote::client_headers(request, &hub)
        .send()
        .await
        .map_err(|err| err.without_url().to_string())?;
    let status = response.status().as_u16();
    if status == 401 && remote.unauthorized(&hub) {
        desktop::refresh_tray(&app);
    }
    let body = response
        .text()
        .await
        .map_err(|err| err.without_url().to_string())?;
    if method == Method::POST
        && url.path() == "/v1/hub/name"
        && (200..300).contains(&status)
        && remote.note_hub_name_updated(&hub, &body)
    {
        desktop::refresh_tray(&app);
    }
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
    #[cfg(feature = "bundled-hub")]
    startup: startup::BundledHub,
}

#[cfg(not(feature = "bundled-hub"))]
const NO_LOCAL_HUB: &str = "当前构建未内置本机 Hub";

#[cfg(feature = "bundled-hub")]
type HubStatus = startup::HubStatus;
#[cfg(not(feature = "bundled-hub"))]
type HubStatus = serde_json::Value;

/// Whether the local Hub runs, its versions, start time and whether the person stopped it.
#[tauri::command]
async fn hub_status(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    relay: State<'_, HubRelay>,
) -> Result<HubStatus, String> {
    #[cfg(feature = "bundled-hub")]
    {
        let ui = app.package_info().version.to_string();
        return Ok(relay.startup.status(&client, &ui).await);
    }
    #[cfg(not(feature = "bundled-hub"))]
    {
        let _ = (app, client, relay);
        Err(NO_LOCAL_HUB.into())
    }
}

/// Start the local Hub (also allows automatic starts again). Returns the new status.
#[tauri::command]
async fn hub_start(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    relay: State<'_, HubRelay>,
) -> Result<HubStatus, String> {
    #[cfg(feature = "bundled-hub")]
    {
        relay.startup.start(&client).await?;
        desktop::refresh_tray(&app);
        let ui = app.package_info().version.to_string();
        return Ok(relay.startup.status(&client, &ui).await);
    }
    #[cfg(not(feature = "bundled-hub"))]
    {
        let _ = (app, client, relay);
        Err(NO_LOCAL_HUB.into())
    }
}

/// Stop the local Hub; `agents` also stops the agents (`crossagents hub stop --agents`).
/// It stays down until `hub_start` or the app is reopened. Returns the new status.
#[tauri::command]
async fn hub_stop(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    relay: State<'_, HubRelay>,
    agents: Option<bool>,
) -> Result<HubStatus, String> {
    #[cfg(feature = "bundled-hub")]
    {
        relay.startup.stop(agents.unwrap_or(false)).await?;
        desktop::refresh_tray(&app);
        let ui = app.package_info().version.to_string();
        return Ok(relay.startup.status(&client, &ui).await);
    }
    #[cfg(not(feature = "bundled-hub"))]
    {
        let _ = (app, client, relay, agents);
        Err(NO_LOCAL_HUB.into())
    }
}

/// Stop the Hub and start the bundled version ("restart to update"). Returns the new status.
#[tauri::command]
async fn hub_restart(
    app: tauri::AppHandle,
    client: State<'_, Client>,
    relay: State<'_, HubRelay>,
) -> Result<HubStatus, String> {
    #[cfg(feature = "bundled-hub")]
    {
        relay.startup.restart().await?;
        desktop::refresh_tray(&app);
        let ui = app.package_info().version.to_string();
        return Ok(relay.startup.status(&client, &ui).await);
    }
    #[cfg(not(feature = "bundled-hub"))]
    {
        let _ = (app, client, relay);
        Err(NO_LOCAL_HUB.into())
    }
}

/// The last `lines` (default 200, at most 2000) of the newest Hub log, credentials masked.
#[tauri::command]
async fn hub_logs(lines: Option<usize>) -> Result<serde_json::Value, String> {
    #[cfg(feature = "bundled-hub")]
    {
        let logs = tauri::async_runtime::spawn_blocking(move || startup::logs(lines))
            .await
            .map_err(|err| err.to_string())??;
        serde_json::to_value(logs).map_err(|err| err.to_string())
    }
    #[cfg(not(feature = "bundled-hub"))]
    {
        let _ = lines;
        Err(NO_LOCAL_HUB.into())
    }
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
    if let Some(previous) = relay.abort.lock().expect("Hub relay").replace(abort) {
        previous.abort();
    }
    let mut switch_rx = remote.subscribe_active_switch();
    let task = async {
        #[cfg(feature = "bundled-hub")]
        if !remote.is_remote() {
            relay.startup.ensure_running(&client).await?;
        }
        stream_hub_events(&app, &client, &remote, last_id, frames).await
    };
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
struct RevokedDeviceRef {
    id: String,
}

#[derive(Deserialize)]
struct RevokedEventData {
    device: RevokedDeviceRef,
}

#[derive(Deserialize)]
struct RevokedEventEnvelope {
    data: RevokedEventData,
}

async fn stream_hub_events(
    app: &tauri::AppHandle,
    client: &Client,
    remote: &remote::Remote,
    last_id: Option<String>,
    frames: Channel<StreamFrame>,
) -> Result<(), String> {
    let hub = remote.hub().await?;
    let mut url = hub.base.join("/v1/events").map_err(|err| err.to_string())?;
    if last_id.is_none() {
        url.set_query(Some("live=true"));
    }
    let mut request = client
        .get(url)
        .bearer_auth(&hub.token)
        .header("accept", "text/event-stream");
    if let Some(id) = last_id {
        request = request.header("last-event-id", id);
    }
    // Bound the wait for headers while letting the SSE response body stay open.
    let request = remote::client_headers(request, &hub);
    let response = tokio::time::timeout(Duration::from_secs(10), request.send())
        .await
        .map_err(|_| "Timed out opening the Hub event stream")?
        .map_err(|err| err.without_url().to_string())?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED && remote.unauthorized(&hub) {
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
        let revoked_self = event.event == "device.revoked"
            && hub.remote_host_id.is_some()
            && serde_json::from_str::<RevokedEventEnvelope>(&event.data)
                .is_ok_and(|env| hub.remote_host_id.as_deref() == Some(env.data.device.id.as_str()));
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
            if remote.unauthorized(&hub) {
                desktop::refresh_tray(app);
            }
            break;
        }
    }
    Ok(())
}

fn main() {
    // The updater enables TLS on the shared reqwest build without selecting a process-wide provider.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build()
        .expect("build local Hub client");
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        hub_request,
        hub_events,
        desktop::pick_folder,
        desktop::open_path,
        desktop::write_clipboard,
        desktop::set_theme,
        desktop::window_command,
        desktop::notify,
        desktop::listen_for_notice,
        remote::connection_get,
        remote::connection_pair_code,
        remote::connection_use,
        remote::connection_switch_host,
        remote::connection_rename_host,
        remote::connection_reconnect_host,
        remote::connection_forget_host,
        remote::connection_dismiss_revoked_notice,
        remote::connection_reconnect,
        remote::connection_forget,
        hub_status,
        hub_start,
        hub_stop,
        hub_restart,
        hub_logs,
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
        file_preview::browser_local_file_url,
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
    tauri::Builder::default()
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
            // After an automatic update made while the window was hidden, stay in the tray.
            if !updates::take_hidden_restart() {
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
        })
        .build(tauri::generate_context!())
        .expect("build CrossAgents Tauri")
        .run(|app, event| {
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
