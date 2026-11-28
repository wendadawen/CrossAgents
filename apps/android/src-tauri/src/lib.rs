use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossagents_link_wasm::http1::{SseError, build_http1_request, read_http1_response, stream_http1_sse};
use crossagents_link_wasm::protocol::{
    ALPN, Hello, Invite, Reply, candidate_relays, parse_target,
};
use futures_util::stream::{FuturesUnordered, StreamExt};
use iroh::endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, Watcher as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{State, ipc::Channel};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

const MAX_HELLO_LINE: usize = 16 * 1024;
const ONLINE_WAIT_PRIMARY: Duration = Duration::from_millis(4_500);
const ONLINE_WAIT_FALLBACK: Duration = Duration::from_millis(3_500);
const PRIMARY_HEAD_START: Duration = Duration::from_millis(3_500);
const FALLBACK_WAVE_SIZE: usize = 2;
const QUIC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);
const QUIC_KEEP_ALIVE: Duration = Duration::from_secs(15);
/// Tolerate mobile background pauses without keeping dead QUIC sockets around for 10 minutes.
const QUIC_MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const TUNNEL_READ_BUF: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Default)]
struct LinkState {
    session: AsyncMutex<Option<Arc<NativeSession>>>,
    sse: Arc<StdMutex<HashMap<u64, oneshot::Sender<()>>>>,
    next_sse_id: AtomicU64,
    session_gen: AtomicU64,
    dial_cancel: StdMutex<Option<watch::Sender<bool>>>,
}

impl LinkState {
    fn cancel_all_sse(&self) {
        let senders: Vec<_> = {
            let mut guard = self.sse.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().map(|(_, tx)| tx).collect()
        };
        for tx in senders {
            let _ = tx.send(());
        }
    }
}

struct NativeSession {
    id: u64,
    endpoint: Endpoint,
    conn: Connection,
    token: String,
    client_os: String,
}

impl NativeSession {
    async fn open_pipelined_tunnel(
        &self,
        http_req: &[u8],
    ) -> Result<(SendStream, BufReader<RecvStream>), String> {
        let (mut send, recv) = self
            .conn
            .open_bi()
            .await
            .map_err(|e| json_err("disconnected", &format!("隧道连接已断开：{e}")))?;
        let mut hello = serde_json::to_vec(&Hello::Tunnel {
            token: self.token.clone(),
        })
        .map_err(|e| json_err("disconnected", &format!("序列化握手消息失败：{e}")))?;
        hello.push(b'\n');
        hello.extend_from_slice(http_req);
        send.write_all(&hello)
            .await
            .map_err(|e| json_err("disconnected", &format!("发送隧道请求失败：{e}")))?;
        let _ = send.flush().await;

        let mut recv = BufReader::with_capacity(TUNNEL_READ_BUF, recv);
        let reply = read_reply_line(&mut recv)
            .await
            .map_err(|e| json_err("disconnected", &e))?;
        if !reply.ok {
            let code = reply.code.as_deref().unwrap_or("error");
            let msg = reply.error.unwrap_or_else(|| "中心拒绝了隧道请求".into());
            return Err(json_err(code, &msg));
        }
        Ok((send, recv))
    }

    fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }

    async fn close(&self) {
        self.conn.close(0u32.into(), b"client-close");
        let _ = tokio::time::timeout(Duration::from_secs(2), self.endpoint.close()).await;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeConnectConfig {
    endpoint: String,
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    custom_relay: bool,
    #[serde(default)]
    addrs: Vec<String>,
    token: String,
    #[serde(default)]
    os: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectReply {
    session_id: u64,
    relay: String,
    direct: bool,
}

#[derive(Serialize)]
struct HttpReply {
    status: u16,
    body: String,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum NativeLinkEvent {
    Path { direct: bool },
    Closed,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum NativeSseFrame {
    Event {
        data: String,
    },
    Error {
        code: String,
        status: u16,
        message: String,
    },
}

struct DialFailure {
    code: &'static str,
    message: String,
}

struct SingleAttemptErr {
    relay: RelayUrl,
    relay_connected: bool,
    relay_error: Option<String>,
    connect_error: String,
    elapsed_ms: u64,
}

impl SingleAttemptErr {
    fn short_label(&self) -> String {
        let host = self.relay.host_str().unwrap_or(self.relay.as_str());
        let ws_state = if self.relay_connected {
            "中继已连通".to_owned()
        } else if let Some(err) = &self.relay_error {
            format!("中继未连上({err})")
        } else {
            "中继未就绪".to_owned()
        };
        format!(
            "{host} [{ws_state}, {}ms]: {}",
            self.elapsed_ms, self.connect_error
        )
    }
}

fn json_err(code: &str, message: &str) -> String {
    json!({ "code": code, "message": message }).to_string()
}

fn is_direct(conn: &Connection) -> bool {
    conn.paths()
        .iter()
        .any(|path| path.is_selected() && path.is_ip())
}

fn parse_addrs(raw: &[String]) -> Vec<SocketAddr> {
    raw.iter().filter_map(|addr| addr.parse().ok()).collect()
}

fn inspect_relay_status(endpoint: &Endpoint) -> (bool, Option<String>) {
    let statuses = endpoint.home_relay_status().get();
    let connected = statuses.iter().any(|s| s.is_connected());
    let last_err = statuses
        .iter()
        .find_map(|s| s.last_error().map(|e| format!("{e:#}")));
    (connected, last_err)
}

async fn bind_single_relay_endpoint(relay: RelayUrl) -> Result<Endpoint, String> {
    let mut transport_builder = QuicTransportConfig::builder()
        .keep_alive_interval(QUIC_KEEP_ALIVE);
    if let Ok(timeout) = QUIC_MAX_IDLE_TIMEOUT.try_into() {
        transport_builder = transport_builder.max_idle_timeout(Some(timeout));
    }
    let transport = transport_builder.build();
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::custom([relay]))
        .transport_config(transport)
        .bind()
        .await
        .map_err(|e| format!("初始化 Android iroh 节点失败：{e}"))
}

async fn dial_one_relay(
    endpoint_id: EndpointId,
    relay: RelayUrl,
    addrs: Vec<SocketAddr>,
    online_wait: Duration,
    mut cancel_rx: Option<watch::Receiver<bool>>,
) -> Result<(Endpoint, Connection, RelayUrl), SingleAttemptErr> {
    let started = Instant::now();
    let endpoint = match bind_single_relay_endpoint(relay.clone()).await {
        Ok(ep) => ep,
        Err(err) => {
            return Err(SingleAttemptErr {
                relay,
                relay_connected: false,
                relay_error: Some(err.clone()),
                connect_error: err,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
    };

    let cancelled_before_connect = if let Some(rx) = cancel_rx.as_mut() {
        tokio::select! {
            biased;
            _ = rx.changed() => *rx.borrow(),
            _ = tokio::time::timeout(online_wait, endpoint.online()) => false,
        }
    } else {
        let _ = tokio::time::timeout(online_wait, endpoint.online()).await;
        false
    };

    if cancelled_before_connect {
        endpoint.close().await;
        return Err(SingleAttemptErr {
            relay,
            relay_connected: false,
            relay_error: None,
            connect_error: "cancelled".into(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }

    let mut addr = EndpointAddr::new(endpoint_id).with_relay_url(relay.clone());
    for ip in addrs {
        addr = addr.with_ip_addr(ip);
    }

    let connect_fut = async {
        match tokio::time::timeout(QUIC_HANDSHAKE_TIMEOUT, endpoint.connect(addr, ALPN)).await {
            Ok(Ok(conn)) => Ok(conn),
            Ok(Err(e)) => Err(format!("{e}")),
            Err(_) => Err(format!(
                "QUIC 握手超时（{}s）",
                QUIC_HANDSHAKE_TIMEOUT.as_secs()
            )),
        }
    };
    let connect_res = if let Some(rx) = cancel_rx.as_mut() {
        tokio::select! {
            biased;
            _ = rx.changed() => Err("cancelled".to_owned()),
            res = connect_fut => res,
        }
    } else {
        connect_fut.await
    };

    match connect_res {
        Ok(conn) => Ok((endpoint, conn, relay)),
        Err(connect_error) => {
            let (relay_connected, relay_error) = inspect_relay_status(&endpoint);
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(3), endpoint.close()).await;
            });
            Err(SingleAttemptErr {
                relay,
                relay_connected,
                relay_error,
                connect_error,
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
    }
}

async fn wait_external_cancel(rx: &mut Option<watch::Receiver<bool>>) {
    if let Some(rx) = rx.as_mut() {
        if *rx.borrow() {
            return;
        }
        let _ = rx.changed().await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn dial_hub(
    endpoint_id: EndpointId,
    preferred_relay: Option<RelayUrl>,
    custom_relay: bool,
    addrs: Vec<SocketAddr>,
    mut external_cancel: Option<watch::Receiver<bool>>,
) -> Result<(Endpoint, Connection, RelayUrl), DialFailure> {
    if external_cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(DialFailure {
            code: "cancelled",
            message: "连接已被取消".into(),
        });
    }
    let candidates = candidate_relays(preferred_relay, custom_relay).map_err(|message| {
        DialFailure {
            code: "bad_config",
            message,
        }
    })?;

    let Some((first, rest)) = candidates.split_first() else {
        return Err(DialFailure {
            code: "bad_config",
            message: "没有可用的中继地址".into(),
        });
    };

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let mut race = FuturesUnordered::new();
    race.push(dial_one_relay(
        endpoint_id,
        first.clone(),
        addrs.clone(),
        ONLINE_WAIT_PRIMARY,
        Some(cancel_rx.clone()),
    ));

    let mut launched_wave1 = custom_relay || rest.is_empty();
    let mut launched_tail = custom_relay || rest.len() <= FALLBACK_WAVE_SIZE;
    let (wave1, tail) = rest.split_at(rest.len().min(FALLBACK_WAVE_SIZE));
    let mut failures = Vec::new();

    while !race.is_empty() {
        let next_res = if !launched_wave1 {
            tokio::select! {
                biased;
                _ = wait_external_cancel(&mut external_cancel) => {
                    let _ = cancel_tx.send(true);
                    tokio::spawn(async move {
                        while let Some(other) = race.next().await {
                            if let Ok((ep, conn, _)) = other {
                                conn.close(0u32.into(), b"dial-cancelled");
                                let _ = tokio::time::timeout(Duration::from_secs(3), ep.close()).await;
                            }
                        }
                    });
                    return Err(DialFailure {
                        code: "cancelled",
                        message: "连接已被取消".into(),
                    });
                }
                res = race.next() => Some(res),
                _ = tokio::time::sleep(PRIMARY_HEAD_START) => None,
            }
        } else {
            tokio::select! {
                biased;
                _ = wait_external_cancel(&mut external_cancel) => {
                    let _ = cancel_tx.send(true);
                    tokio::spawn(async move {
                        while let Some(other) = race.next().await {
                            if let Ok((ep, conn, _)) = other {
                                conn.close(0u32.into(), b"dial-cancelled");
                                let _ = tokio::time::timeout(Duration::from_secs(3), ep.close()).await;
                            }
                        }
                    });
                    return Err(DialFailure {
                        code: "cancelled",
                        message: "连接已被取消".into(),
                    });
                }
                res = race.next() => Some(res),
            }
        };

        match next_res {
            None => {
                launched_wave1 = true;
                for relay in wave1 {
                    race.push(dial_one_relay(
                        endpoint_id,
                        relay.clone(),
                        addrs.clone(),
                        ONLINE_WAIT_FALLBACK,
                        Some(cancel_rx.clone()),
                    ));
                }
            }
            Some(Some(Ok(connected))) => {
                let _ = cancel_tx.send(true);
                tokio::spawn(async move {
                    while let Some(other) = race.next().await {
                        if let Ok((ep, conn, _)) = other {
                            conn.close(0u32.into(), b"fallback-loser");
                            let _ = tokio::time::timeout(Duration::from_secs(3), ep.close()).await;
                        }
                    }
                });
                return Ok(connected);
            }
            Some(Some(Err(err))) => {
                if err.connect_error != "cancelled" {
                    failures.push(err);
                }
                if !launched_wave1 {
                    launched_wave1 = true;
                    for relay in wave1 {
                        race.push(dial_one_relay(
                            endpoint_id,
                            relay.clone(),
                            addrs.clone(),
                            ONLINE_WAIT_FALLBACK,
                            Some(cancel_rx.clone()),
                        ));
                    }
                } else if race.is_empty() && !launched_tail {
                    launched_tail = true;
                    for relay in tail {
                        race.push(dial_one_relay(
                            endpoint_id,
                            relay.clone(),
                            addrs.clone(),
                            ONLINE_WAIT_FALLBACK,
                            Some(cancel_rx.clone()),
                        ));
                    }
                }
            }
            Some(None) => break,
        }
    }

    let details = failures
        .iter()
        .map(SingleAttemptErr::short_label)
        .collect::<Vec<_>>()
        .join("；");
    let any_relay_ok = failures.iter().any(|f| f.relay_connected);
    if !any_relay_ok {
        Err(DialFailure {
            code: "relay_unreachable",
            message: format!("无法连接中继服务器，请检查手机网络或自建中继：{details}"),
        })
    } else {
        Err(DialFailure {
            code: "hub_offline",
            message: format!(
                "已连上中继但未收到中心电脑响应（请确认中心在线、内置打洞为「在线」，或中心刚切换了中继）：{details}"
            ),
        })
    }
}

async fn write_json_line(send: &mut SendStream, value: &Hello) -> Result<(), String> {
    let mut bytes =
        serde_json::to_vec(value).map_err(|e| format!("序列化握手消息失败：{e}"))?;
    bytes.push(b'\n');
    send.write_all(&bytes)
        .await
        .map_err(|e| format!("发送握手消息失败：{e}"))?;
    let _ = send.flush().await;
    Ok(())
}

async fn read_reply_line(recv: &mut BufReader<RecvStream>) -> Result<Reply, String> {
    let mut line = Vec::new();
    (&mut *recv)
        .take(MAX_HELLO_LINE as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| format!("读取中心握手应答失败：{e}"))?;
    if line.last() != Some(&b'\n') {
        return Err("中心在完成握手前关闭了连接".into());
    }
    serde_json::from_slice(&line).map_err(|e| format!("中心返回了无效的 JSON 应答：{e}"))
}

#[tauri::command]
fn link_decode_invite(code: String) -> Value {
    match Invite::decode(&code) {
        Ok(inv) => json!({
            "ok": true,
            "host": inv.host,
            "expires": inv.expires,
            "has_relay": inv.relay.is_some(),
            "relay": inv.sanitized_relay_string(),
            "custom_relay": inv.custom_relay,
            "lan_addrs": inv.addrs.len(),
        }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

#[tauri::command]
async fn link_redeem_invite(
    code: String,
    device_name: String,
    os: String,
) -> Result<Value, String> {
    let invite = match Invite::decode(&code) {
        Ok(inv) => inv,
        Err(error) => return Ok(json!({ "ok": false, "error": error, "code": "bad_config" })),
    };
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    if invite.expires <= now_secs {
        return Ok(json!({
            "ok": false,
            "error": "这个配对码已经过期，请在中心电脑重新生成一个",
            "code": "bad_config"
        }));
    }
    let (endpoint_id, preferred_relay, custom_relay) = match invite.parsed_target() {
        Ok(target) => target,
        Err(error) => return Ok(json!({ "ok": false, "error": error, "code": "bad_config" })),
    };
    let name = device_name.trim();
    let name = if name.is_empty() { "我的 Android" } else { name };
    let os = os.trim();
    let os = if os.is_empty() { "android" } else { os };
    let addrs = parse_addrs(&invite.addrs);

    let (endpoint, conn, active_relay) =
        match dial_hub(endpoint_id, preferred_relay, custom_relay, addrs, None).await {
            Ok(ok) => ok,
            Err(err) => return Ok(json!({ "ok": false, "error": err.message, "code": err.code })),
        };

    let outcome = async {
        let (mut send, recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("无法打开加密流：{e}"))?;
        write_json_line(
            &mut send,
            &Hello::Redeem {
                secret: invite.secret.clone(),
                name: name.to_owned(),
                os: Some(os.to_owned()),
            },
        )
        .await?;
        let mut recv = BufReader::new(recv);
        let reply = read_reply_line(&mut recv).await?;
        conn.close(0u32.into(), b"redeem-done");
        if !reply.ok {
            return Err(reply
                .error
                .unwrap_or_else(|| "中心拒绝了该配对码".into()));
        }
        let mut paired = reply
            .paired
            .ok_or_else(|| "中心配对回复中缺少设备凭据".to_owned())?;
        paired["host"] = invite.host.clone().into();
        paired["endpoint"] = invite.endpoint.clone().into();
        paired["relay"] = active_relay.to_string().into();
        paired["custom_relay"] = invite.custom_relay.into();
        paired["addrs"] = invite.addrs.clone().into();
        Ok::<Value, String>(paired)
    }
    .await;

    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(3), endpoint.close()).await;
    });

    match outcome {
        Ok(paired) => Ok(json!({ "ok": true, "paired": paired })),
        Err(error) => Ok(json!({ "ok": false, "error": error, "code": "transport" })),
    }
}

#[tauri::command]
async fn link_connect(
    state: State<'_, LinkState>,
    config: NativeConnectConfig,
    events: Channel<NativeLinkEvent>,
) -> Result<ConnectReply, String> {
    let my_gen = state.session_gen.fetch_add(1, Ordering::AcqRel) + 1;
    let (cancel_tx, cancel_rx) = watch::channel(false);
    if let Some(prev_cancel) = state
        .dial_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(cancel_tx)
    {
        let _ = prev_cancel.send(true);
    }

    state.cancel_all_sse();
    let previous = {
        let mut guard = state.session.lock().await;
        guard.take()
    };
    if let Some(prev) = previous {
        prev.close().await;
    }

    let (endpoint_id, preferred_relay, custom_relay) =
        parse_target(&config.endpoint, config.relay.as_deref(), config.custom_relay)
            .map_err(|e| json_err("bad_config", &e))?;
    let addrs = parse_addrs(&config.addrs);
    let (endpoint, conn, active_relay) = dial_hub(
        endpoint_id,
        preferred_relay,
        custom_relay,
        addrs,
        Some(cancel_rx),
    )
    .await
    .map_err(|err| json_err(err.code, &err.message))?;

    let client_os = config
        .os
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("android")
        .to_owned();
    let relay_str = active_relay.to_string();
    let direct = is_direct(&conn);
    let watch_conn = conn.clone();
    let session = Arc::new(NativeSession {
        id: my_gen,
        endpoint,
        conn,
        token: config.token,
        client_os,
    });
    {
        let mut guard = state.session.lock().await;
        if state.session_gen.load(Ordering::Acquire) != my_gen {
            drop(guard);
            session.close().await;
            return Err(json_err("cancelled", "连接已被新会话取代"));
        }
        *guard = Some(session);
    }

    let mut last_direct = direct;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = watch_conn.closed() => break,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            if watch_conn.close_reason().is_some() {
                break;
            }
            let current = is_direct(&watch_conn);
            if current != last_direct {
                last_direct = current;
                if events.send(NativeLinkEvent::Path { direct: current }).is_err() {
                    break;
                }
            }
        }
        let _ = events.send(NativeLinkEvent::Closed);
    });

    Ok(ConnectReply {
        session_id: my_gen,
        relay: relay_str,
        direct,
    })
}

#[tauri::command]
async fn link_request(
    state: State<'_, LinkState>,
    method: String,
    path: String,
    body: Option<String>,
) -> Result<HttpReply, String> {
    let session = {
        let guard = state.session.lock().await;
        guard
            .as_ref()
            .cloned()
            .ok_or_else(|| json_err("disconnected", "尚未建立到中心电脑的连接"))?
    };
    let req_bytes = build_http1_request(
        &method,
        &path,
        &session.token,
        &session.client_os,
        body.as_deref(),
        None,
    );
    let exec = async {
        let (mut send, mut recv) = session.open_pipelined_tunnel(&req_bytes).await?;
        let response = read_http1_response(&mut recv)
            .await
            .map_err(|e| json_err("transport", &e))?;
        let _ = send.finish();
        Ok::<_, String>(response)
    };
    let response = match tokio::time::timeout(REQUEST_TIMEOUT, exec).await {
        Ok(res) => res?,
        Err(_) => {
            return Err(json_err(
                "transport",
                &format!("连接请求超时（{}s，{method} {path}）", REQUEST_TIMEOUT.as_secs()),
            ));
        }
    };
    if response.status == 401 {
        return Err(json_err(
            "unauthorized",
            "设备授权已失效或被中心吊销，请重新扫码配对",
        ));
    }
    Ok(HttpReply {
        status: response.status,
        body: response.body,
    })
}

#[tauri::command]
async fn link_subscribe_events(
    state: State<'_, LinkState>,
    since: Option<u64>,
    frames: Channel<NativeSseFrame>,
) -> Result<u64, String> {
    let session = {
        let guard = state.session.lock().await;
        guard
            .as_ref()
            .cloned()
            .ok_or_else(|| json_err("disconnected", "尚未建立到中心电脑的连接"))?
    };
    let path = match since {
        Some(seq) if seq > 0 => format!("/v1/events?since={seq}"),
        _ => "/v1/events?live=true".to_owned(),
    };
    let req_bytes = build_http1_request(
        "GET",
        &path,
        &session.token,
        &session.client_os,
        None,
        Some("text/event-stream"),
    );
    let (send, recv) = match tokio::time::timeout(
        REQUEST_TIMEOUT,
        session.open_pipelined_tunnel(&req_bytes),
    )
    .await
    {
        Ok(res) => res?,
        Err(_) => {
            return Err(json_err("disconnected", "打开实时事件流超时"));
        }
    };
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let id = state.next_sse_id.fetch_add(1, Ordering::Relaxed) + 1;
    state
        .sse
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, cancel_tx);

    let sse_map = Arc::clone(&state.sse);
    let watch_conn = session.conn.clone();
    tokio::spawn(async move {
        let mut keep_send = send;
        let res = tokio::select! {
            res = stream_http1_sse(recv, cancel_rx, |payload| {
                let _ = frames.send(NativeSseFrame::Event { data: payload });
            }) => res,
            _ = watch_conn.closed() => Err(SseError {
                status: 0,
                message: "QUIC 连接已关闭".into(),
            }),
        };
        sse_map.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let _ = keep_send.finish();
        if let Err(err) = res {
            let code = if err.status == 401 {
                "unauthorized".to_owned()
            } else {
                "stream_closed".to_owned()
            };
            let _ = frames.send(NativeSseFrame::Error {
                code,
                status: err.status,
                message: err.message,
            });
        }
    });

    Ok(id)
}

#[tauri::command]
fn link_unsubscribe_events(state: State<'_, LinkState>, id: u64) {
    if let Some(tx) = state
        .sse
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id)
    {
        let _ = tx.send(());
    }
}

#[tauri::command]
async fn link_is_closed(state: State<'_, LinkState>) -> Result<bool, String> {
    let guard = state.session.lock().await;
    Ok(guard.as_ref().is_none_or(|session| session.is_closed()))
}

#[tauri::command]
async fn link_disconnect(state: State<'_, LinkState>, session_id: Option<u64>) -> Result<(), String> {
    let to_close = match session_id {
        Some(id) => {
            let mut guard = state.session.lock().await;
            if guard.as_ref().is_some_and(|session| session.id == id) {
                state.cancel_all_sse();
                guard.take()
            } else {
                None
            }
        }
        None => {
            state.session_gen.fetch_add(1, Ordering::AcqRel);
            if let Some(tx) = state
                .dial_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = tx.send(true);
            }
            state.cancel_all_sse();
            state.session.lock().await.take()
        }
    };
    if let Some(prev) = to_close {
        prev.close().await;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(LinkState::default())
        .invoke_handler(tauri::generate_handler![
            link_decode_invite,
            link_redeem_invite,
            link_connect,
            link_request,
            link_subscribe_events,
            link_unsubscribe_events,
            link_is_closed,
            link_disconnect,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CrossAgents Android");
}
