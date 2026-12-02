use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State as HttpState},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{Notify, oneshot};

use crate::{
    browser::{Action, BrowserActionResult, BrowserConsoleEntry, OkReply, is_internal_host},
    remote::Remote,
};

const PORT: u16 = 7422;
const ALIVE: Duration = Duration::from_secs(20);

#[derive(Clone, Deserialize)]
struct Reported {
    id: Option<u32>,
    url: Option<String>,
    title: Option<String>,
    #[serde(default)]
    active: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    tab: String,
    raw_id: u32,
    url: String,
    title: String,
    active: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeStatus {
    connected: bool,
    extension_dir: PathBuf,
    port: u16,
    tabs: Vec<Tab>,
}

#[derive(Serialize)]
pub struct ExtensionDirReply {
    dir: String,
}

#[derive(Debug, Deserialize)]
pub struct ChromeActionInput {
    #[serde(default, alias = "hostId")]
    host_id: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    selector: Option<String>,
    #[serde(default)]
    max_chars: Option<u32>,
    #[serde(default, rename = "ref")]
    reference: Option<u32>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    text_gone: Option<String>,
    #[serde(default)]
    submit: Option<bool>,
    #[serde(default)]
    clear: Option<bool>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    dy: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ChromeActionResult {
    Console(Vec<BrowserConsoleEntry>),
    Open {
        tab: String,
        url: String,
        title: String,
    },
    Screenshot {
        image_base64: String,
        mime: String,
    },
    Page(BrowserActionResult),
}

#[derive(Deserialize)]
struct Poll {
    tabs: Vec<Reported>,
}

#[derive(Deserialize)]
struct Reply {
    id: u64,
    ok: bool,
    value: Option<Value>,
    error: Option<String>,
}

#[derive(Default)]
struct Queue {
    host_id: Option<String>,
    tabs: Vec<Tab>,
    last: Option<Instant>,
    commands: VecDeque<Value>,
    pending: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
}

impl Queue {
    fn connected(&self) -> bool {
        self.last.is_some_and(|last| last.elapsed() < ALIVE)
    }

    fn reconcile_host(&mut self, active_host: Option<&str>) -> bool {
        let normalized = active_host.filter(|host| !host.is_empty());
        if self.host_id.as_deref() == normalized {
            return false;
        }
        self.host_id = normalized.map(str::to_owned);
        self.commands.clear();
        for send in self.pending.drain().map(|(_, send)| send) {
            let _ = send.send(Err("主机已切换，Chrome 操作已取消".into()));
        }
        true
    }
}

fn authorize_request_host(
    requested: Option<&str>,
    active: Option<&str>,
) -> Result<String, String> {
    let host_id = active
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "尚未连接任何主机".to_owned())?;
    if let Some(requested) = requested.filter(|host| !host.is_empty())
        && requested != host_id
    {
        return Err("跨主机 Chrome 操作已拒绝：请求不属于当前主机".into());
    }
    Ok(host_id.to_owned())
}

pub struct Chrome {
    app: AppHandle,
    directory: PathBuf,
    authorization: String,
    state: Mutex<Queue>,
    seq: AtomicU64,
    notify: Notify,
}

impl Chrome {
    pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
        let directory = app.path().app_data_dir()?.join("chrome-extension");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        let key_path = directory.join("bridge.key");
        let current = fs::read_to_string(&key_path).ok().filter(|key| {
            URL_SAFE_NO_PAD
                .decode(key)
                .is_ok_and(|bytes| bytes.len() == 32)
        });
        let key = match current {
            Some(key) => key,
            None => {
                let mut bytes = [0; 32];
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| "无法创建 Chrome 桥接密钥")?;
                let key = URL_SAFE_NO_PAD.encode(bytes);
                fs::write(&key_path, &key)?;
                key
            }
        };
        let manifest = json!({
            "manifest_version": 3,
            "name": "CrossAgents Chrome Bridge",
            "version": "1.2.0",
            "permissions": ["tabs", "debugger", "alarms"],
            "host_permissions": ["http://127.0.0.1/*"],
            "background": { "service_worker": "background.js" },
        });
        fs::write(
            directory.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(
            directory.join("background.js"),
            format!(
                "const BRIDGE = \"http://127.0.0.1:{PORT}\";\nconst BRIDGE_KEY = {};\n{}",
                serde_json::to_string(&key)?,
                include_str!("chrome_worker.js")
            ),
        )?;
        let bridge = Arc::new(Self {
            app: app.clone(),
            directory,
            authorization: format!("Bearer {key}"),
            state: Default::default(),
            seq: AtomicU64::new(1),
            notify: Notify::new(),
        });
        app.manage(bridge.clone());
        tauri::async_runtime::spawn(async move {
            let listener = match tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await {
                Ok(listener) => listener,
                Err(err) => {
                    eprintln!(
                        "[chrome] failed to bind Chrome extension bridge on 127.0.0.1:{PORT}: {err}"
                    );
                    return;
                }
            };
            let router = Router::new()
                .route("/poll", post(poll).options(preflight))
                .route("/reply", post(reply).options(preflight))
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
                .with_state(bridge);
            if let Err(err) = axum::serve(listener, router).await {
                eprintln!("[chrome] Chrome extension bridge stopped unexpectedly: {err}");
            }
        });
        Ok(())
    }

    fn internal_ports(&self) -> Vec<u16> {
        crate::browser::internal_ports(&self.app)
    }

    pub(crate) fn reconcile_active_host(&self, active_host: Option<&str>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reconcile_host(active_host);
    }

    fn tab_id(&self, tab: Option<&str>) -> Result<u32, String> {
        let id = tab
            .and_then(|tab| tab.strip_prefix("chrome:"))
            .and_then(|id| id.parse::<u32>().ok())
            .ok_or("请选择已连接的 Chrome 标签页")?;
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.connected() || !state.tabs.iter().any(|tab| tab.raw_id == id) {
            return Err("Chrome 标签页已断开或已关闭".into());
        }
        Ok(id)
    }

    async fn command_for_host(
        &self,
        expected_host: &str,
        mut command: Value,
    ) -> Result<Value, String> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        let (send, receive) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.host_id.as_deref() != Some(expected_host) {
                return Err("主机已切换，Chrome 操作已取消".into());
            }
            if !state.connected() {
                return Err("请先在 Chrome 加载 CrossAgents 扩展".into());
            }
            if state.pending.len() >= 24 {
                return Err("Chrome 当前等待的操作过多".into());
            }
            command["id"] = json!(id);
            state.commands.push_back(command);
            state.pending.insert(id, send);
        }
        self.notify.notify_one();
        let result = tokio::time::timeout(Duration::from_secs(18), receive).await;
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.pending.remove(&id);
            state.commands.retain(|command| command["id"] != id);
        }
        result
            .map_err(|_| "等待 Chrome 扩展响应超时".to_owned())?
            .map_err(|_| "Chrome 扩展已断开".to_owned())?
    }
}

fn origin(headers: &HeaderMap) -> Option<&str> {
    let name = headers.get(header::ORIGIN)?.to_str().ok()?;
    let id = name.strip_prefix("chrome-extension://")?;
    (id.len() == 32 && id.bytes().all(|byte| (b'a'..=b'p').contains(&byte))).then_some(name)
}

fn cors(origin: &str, mut response: Response) -> Response {
    let headers = response.headers_mut();
    if let Ok(value) = origin.parse() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type"),
    );
    headers.insert(
        "access-control-allow-private-network",
        HeaderValue::from_static("true"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    response
}

async fn preflight(headers: HeaderMap) -> Response {
    origin(&headers).map_or_else(
        || StatusCode::FORBIDDEN.into_response(),
        |origin| cors(origin, StatusCode::NO_CONTENT.into_response()),
    )
}

fn authorized<'a>(bridge: &Chrome, headers: &'a HeaderMap) -> Option<&'a str> {
    let origin = origin(headers)?;
    let provided = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    constant_time_eq::constant_time_eq(provided.as_bytes(), bridge.authorization.as_bytes())
        .then_some(origin)
}

fn browser_url(url: &str, hub_ports: &[u16]) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url
                .host_str()
                .is_some_and(|host| !is_internal_host(host, url.port_or_known_default(), hub_ports))
            && url.username().is_empty()
            && url.password().is_none()
    })
}

async fn poll(
    HttpState(bridge): HttpState<Arc<Chrome>>,
    headers: HeaderMap,
    Json(body): Json<Poll>,
) -> Response {
    let Some(origin) = authorized(&bridge, &headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let hub_ports = bridge.internal_ports();
    let mut commands = {
        let mut state = bridge.state.lock().unwrap_or_else(|e| e.into_inner());
        state.last = Some(Instant::now());
        state.tabs = body
            .tabs
            .into_iter()
            .take(200)
            .filter_map(|tab| {
                let id = tab.id.filter(|id| *id > 0)?;
                let url = tab.url.filter(|url| browser_url(url, &hub_ports))?;
                let title = tab
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| url.clone());
                Some(Tab {
                    tab: format!("chrome:{id}"),
                    raw_id: id,
                    url,
                    title,
                    active: tab.active,
                })
            })
            .collect();
        state.commands.drain(..).collect::<Vec<_>>()
    };
    if commands.is_empty() {
        let _ = tokio::time::timeout(Duration::from_secs(12), bridge.notify.notified()).await;
        commands = bridge
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .commands
            .drain(..)
            .collect();
    }
    let hub_ports = bridge.internal_ports();
    cors(
        origin,
        Json(json!({ "commands": commands, "internalPorts": hub_ports })).into_response(),
    )
}

async fn reply(
    HttpState(bridge): HttpState<Arc<Chrome>>,
    headers: HeaderMap,
    Json(reply): Json<Reply>,
) -> Response {
    let Some(origin) = authorized(&bridge, &headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let mut state = bridge.state.lock().unwrap_or_else(|e| e.into_inner());
    state.last = Some(Instant::now());
    if let Some(send) = state.pending.remove(&reply.id) {
        let result = if reply.ok {
            Ok(reply.value.unwrap_or(Value::Null))
        } else {
            Err(reply.error.unwrap_or_else(|| "Chrome 扩展执行失败".into()))
        };
        let _ = send.send(result);
    }
    cors(origin, Json(json!({ "ok": true })).into_response())
}

#[tauri::command]
pub fn chrome_status(bridge: State<'_, Arc<Chrome>>, remote: State<'_, Remote>) -> ChromeStatus {
    let active = remote.active_host_id();
    bridge.reconcile_active_host(active.as_deref());
    let state = bridge.state.lock().unwrap_or_else(|e| e.into_inner());
    let connected = active.is_some() && state.connected();
    ChromeStatus {
        connected,
        extension_dir: bridge.directory.clone(),
        port: PORT,
        tabs: if connected { state.tabs.clone() } else { Vec::new() },
    }
}

#[tauri::command]
pub fn chrome_open_extension(
    app: AppHandle,
    bridge: State<'_, Arc<Chrome>>,
) -> Result<ExtensionDirReply, String> {
    let path = bridge.directory.to_str().ok_or("扩展目录路径无效")?;
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|err| err.to_string())?;
    Ok(ExtensionDirReply {
        dir: path.to_owned(),
    })
}

async fn run_chrome_command<T: serde::de::DeserializeOwned>(
    bridge: &Chrome,
    remote: &Remote,
    expected_host: &str,
    command: Value,
) -> Result<T, String> {
    let result = bridge.command_for_host(expected_host, command).await?;
    authorize_request_host(Some(expected_host), remote.active_host_id().as_deref())?;
    serde_json::from_value(result).map_err(|_| "Chrome 扩展返回了无效的结果".to_owned())
}

#[tauri::command]
pub async fn chrome_activate(
    bridge: State<'_, Arc<Chrome>>,
    remote: State<'_, Remote>,
    tab: String,
) -> Result<OkReply, String> {
    let expected_host = authorize_request_host(None, remote.active_host_id().as_deref())?;
    bridge.reconcile_active_host(Some(&expected_host));
    let id = bridge.tab_id(Some(&tab))?;
    run_chrome_command(
        &bridge,
        &remote,
        &expected_host,
        json!({ "kind": "activate", "tabId": id }),
    )
    .await
}

#[tauri::command]
pub async fn chrome_action(
    bridge: State<'_, Arc<Chrome>>,
    remote: State<'_, Remote>,
    input: ChromeActionInput,
) -> Result<ChromeActionResult, String> {
    let expected_host = authorize_request_host(
        input.host_id.as_deref(),
        remote.active_host_id().as_deref(),
    )?;
    bridge.reconcile_active_host(Some(&expected_host));
    let tool = input.tool.as_deref().ok_or("缺少 Chrome 操作")?;
    if tool == "browser_open" {
        let hub_ports = bridge.internal_ports();
        let url = input
            .url
            .as_deref()
            .filter(|url| browser_url(url, &hub_ports))
            .ok_or("请填写 HTTP 或 HTTPS 地址")?;
        let id = match input.tab.as_deref() {
            None | Some("chrome" | "chrome:new") => None,
            other => Some(bridge.tab_id(other)?),
        };
        return run_chrome_command(
            &bridge,
            &remote,
            &expected_host,
            json!({ "kind": "open", "url": url, "tabId": id }),
        )
        .await;
    }
    let id = bridge.tab_id(input.tab.as_deref())?;
    if tool == "browser_navigate" {
        let action = input
            .action
            .as_deref()
            .filter(|action| matches!(*action, "back" | "forward" | "reload"))
            .ok_or("无效的导航操作")?;
        return run_chrome_command(
            &bridge,
            &remote,
            &expected_host,
            json!({ "kind": "navigate", "tabId": id, "action": action }),
        )
        .await;
    }
    if tool == "browser_screenshot" {
        return run_chrome_command(
            &bridge,
            &remote,
            &expected_host,
            json!({ "kind": "screenshot", "tabId": id }),
        )
        .await;
    }
    if tool == "browser_console" {
        return run_chrome_command(
            &bridge,
            &remote,
            &expected_host,
            json!({ "kind": "console", "tabId": id }),
        )
        .await;
    }
    if tool == "browser_close" {
        return run_chrome_command(
            &bridge,
            &remote,
            &expected_host,
            json!({ "kind": "close", "tabId": id }),
        )
        .await;
    }
    let page_action = match tool {
        "browser_snapshot" => Action::Snapshot {
            selector: input.selector,
            max_chars: input.max_chars,
        },
        "browser_click" => Action::Click {
            reference: input
                .reference
                .ok_or("无效的元素引用编号（ref 必须为正整数）")?,
        },
        "browser_type" => Action::Type {
            reference: input
                .reference
                .ok_or("无效的元素引用编号（ref 必须为正整数）")?,
            text: input.text.unwrap_or_default(),
            submit: input.submit.unwrap_or(false),
            clear: input.clear.unwrap_or(true),
        },
        "browser_select" => Action::Select {
            reference: input
                .reference
                .ok_or("无效的元素引用编号（ref 必须为正整数）")?,
            value: input.value.unwrap_or_default(),
        },
        "browser_press" => Action::Press {
            key: input.key.unwrap_or_default(),
        },
        "browser_scroll" => Action::Scroll {
            dy: input.dy.unwrap_or(0.0),
            reference: input.reference,
        },
        "browser_probe" => Action::Probe {
            text: input.text,
            text_gone: input.text_gone,
            selector: input.selector,
            url: input.url,
        },
        _ => return Err("这个 Chrome 操作还未接入".into()),
    };
    let script = serde_json::to_string(&page_action).map_err(|err| err.to_string())?;
    let expression = format!("({})({script})", include_str!("browser_page.js"));
    run_chrome_command(
        &bridge,
        &remote,
        &expected_host,
        json!({ "kind": "evaluate", "tabId": id, "expression": expression }),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_url_rejects_file_and_internal_hosts() {
        let hub_ports = [49152];
        assert!(browser_url("https://example.com/app", &hub_ports));
        assert!(browser_url("http://localhost:3000", &hub_ports));
        assert!(!browser_url("file:///etc/passwd", &hub_ports));
        assert!(!browser_url("file:///C:/Windows/win.ini", &hub_ports));
        assert!(!browser_url("http://tauri.localhost/index.html", &hub_ports));
        assert!(!browser_url("http://127.0.0.1:7422/poll", &hub_ports));
        assert!(!browser_url("http://0.0.0.0:1420/", &hub_ports));
        assert!(!browser_url("http://[::]:49152/v1/agents", &hub_ports));
        assert!(!browser_url("http://user:pass@example.com", &hub_ports));
    }

    #[test]
    fn queue_reconcile_host_cancels_pending_and_clears_commands_on_switch() {
        let mut queue = Queue::default();
        assert!(queue.reconcile_host(Some("host-a")));
        assert!(!queue.reconcile_host(Some("host-a")));

        let (tx, mut rx) = oneshot::channel();
        queue.commands.push_back(json!({ "id": 1 }));
        queue.pending.insert(1, tx);

        assert!(queue.reconcile_host(Some("host-b")));
        assert!(queue.commands.is_empty());
        assert!(queue.pending.is_empty());
        assert!(rx.try_recv().unwrap().is_err());

        assert!(queue.reconcile_host(None));
        assert_eq!(queue.host_id, None);
    }

    #[test]
    fn authorize_request_host_blocks_mismatched_and_disconnected_hosts() {
        assert!(authorize_request_host(None, None).is_err());
        assert!(authorize_request_host(Some("host-a"), None).is_err());
        assert!(authorize_request_host(Some("host-b"), Some("host-a")).is_err());
        assert_eq!(
            authorize_request_host(Some("host-a"), Some("host-a")).unwrap(),
            "host-a"
        );
        assert_eq!(
            authorize_request_host(None, Some("host-a")).unwrap(),
            "host-a"
        );
    }

    #[test]
    fn chrome_action_input_and_result_preserve_wire_format() {
        let parsed: ChromeActionInput = serde_json::from_value(json!({
            "hostId": "host-1",
            "tool": "browser_click",
            "tab": "chrome:42",
            "ref": 7,
            "extraIgnored": true
        }))
        .unwrap();
        assert_eq!(parsed.host_id.as_deref(), Some("host-1"));
        assert_eq!(parsed.reference, Some(7));

        for raw in [
            json!({"tab": "chrome:42", "url": "https://example.com", "title": "Example"}),
            json!({"image_base64": "Zm9v", "mime": "image/png"}),
            json!([{"level": "log", "text": "hello", "ts": 123.5}]),
            json!({"ok": true}),
        ] {
            let result: ChromeActionResult = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(serde_json::to_value(&result).unwrap(), raw);
        }
    }
}
