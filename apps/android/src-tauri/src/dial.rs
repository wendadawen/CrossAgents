use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crossagents_link_wasm::protocol::{ALPN, Hello, Reply, candidate_relays};
use futures_util::stream::{FuturesUnordered, StreamExt};
use iroh::endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, Watcher as _};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;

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
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);

pub(crate) struct NativeSession {
    id: u64,
    slot_key: String,
    endpoint: Endpoint,
    conn: Connection,
    token: String,
    client_os: String,
}

impl NativeSession {
    pub(crate) fn new(
        id: u64,
        slot_key: String,
        endpoint: Endpoint,
        conn: Connection,
        token: String,
        client_os: String,
    ) -> Self {
        Self {
            id,
            slot_key,
            endpoint,
            conn,
            token,
            client_os,
        }
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn slot_key(&self) -> &str {
        &self.slot_key
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn client_os(&self) -> &str {
        &self.client_os
    }

    pub(crate) fn watch_conn(&self) -> Connection {
        self.conn.clone()
    }

    pub(crate) async fn open_pipelined_tunnel(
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
            let msg = reply.error.unwrap_or_else(|| "主机拒绝了隧道请求".into());
            return Err(json_err(code, &msg));
        }
        Ok((send, recv))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }

    pub(crate) async fn close(&self) {
        self.conn.close(0u32.into(), b"client-close");
        let _ = tokio::time::timeout(Duration::from_secs(2), self.endpoint.close()).await;
    }
}

pub(crate) struct DialFailure {
    pub(crate) code: &'static str,
    pub(crate) message: String,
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

pub(crate) fn json_err(code: &str, message: &str) -> String {
    json!({ "code": code, "message": message }).to_string()
}

pub(crate) fn is_direct(conn: &Connection) -> bool {
    conn.paths()
        .iter()
        .any(|path| path.is_selected() && path.is_ip())
}

pub(crate) fn parse_addrs(raw: &[String]) -> Vec<SocketAddr> {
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
    let mut transport_builder = QuicTransportConfig::builder().keep_alive_interval(QUIC_KEEP_ALIVE);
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

async fn wait_cancel(rx: &mut Option<watch::Receiver<bool>>) {
    if let Some(rx) = rx.as_mut() {
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    } else {
        std::future::pending::<()>().await;
    }
}

async fn wait_head_start(armed: bool) {
    if armed {
        tokio::time::sleep(PRIMARY_HEAD_START).await;
    } else {
        std::future::pending::<()>().await;
    }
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

    let cancelled_before_connect = tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel_rx) => true,
        _ = tokio::time::timeout(online_wait, endpoint.online()) => false,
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
    let connect_res = tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel_rx) => Err("cancelled".to_owned()),
        res = connect_fut => res,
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

pub(crate) async fn dial_hub(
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
        let next_res = tokio::select! {
            biased;
            _ = wait_cancel(&mut external_cancel) => {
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
            _ = wait_head_start(!launched_wave1) => None,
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
                "已连上中继但未收到主机响应（请确认主机在线、内置打洞为「在线」，或主机刚切换了中继）：{details}"
            ),
        })
    }
}

pub(crate) async fn write_json_line(send: &mut SendStream, value: &Hello) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| format!("序列化握手消息失败：{e}"))?;
    bytes.push(b'\n');
    send.write_all(&bytes)
        .await
        .map_err(|e| format!("发送握手消息失败：{e}"))?;
    let _ = send.flush().await;
    Ok(())
}

pub(crate) async fn read_reply_line(recv: &mut BufReader<RecvStream>) -> Result<Reply, String> {
    let mut line = Vec::new();
    (&mut *recv)
        .take(MAX_HELLO_LINE as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| format!("读取主机握手应答失败：{e}"))?;
    if line.last() != Some(&b'\n') {
        return Err("主机在完成握手前关闭了连接".into());
    }
    serde_json::from_slice(&line).map_err(|e| format!("主机返回了无效的 JSON 应答：{e}"))
}
