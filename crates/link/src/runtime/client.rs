//! The client's side: redeeming a pairing code and the local forward to a hub.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use iroh::Endpoint;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::BufReader;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use super::framing::{read_line, write_line};
use super::{Event, LinkError, Target, bind};
use crate::proto::{ALPN, DIAL_TIMEOUT, HELLO_TIMEOUT, Hello, Invite, PairedCredentials, Reply};

/// Opens a connection and asks the hub to redeem a pairing code.
pub async fn redeem(
    invite: &Invite,
    name: &str,
    os: Option<&str>,
    proxy: Option<String>,
) -> Result<PairedCredentials, LinkError> {
    let setup = |e: anyhow::Error| LinkError::Setup(format!("{e:#}"));
    let target = invite.target().map_err(setup)?;
    let endpoint = bind(None, false, &target.network(proxy))
        .await
        .map_err(setup)?;
    let hello = Hello::Redeem {
        secret: invite.secret.clone(),
        name: name.into(),
        os: os.map(str::to_owned),
    };
    let result = redeem_on(&endpoint, &target, &hello).await;
    endpoint.close().await;
    result
}

async fn redeem_on(
    endpoint: &Endpoint,
    target: &Target,
    hello: &Hello,
) -> Result<PairedCredentials, LinkError> {
    let connection = dial(endpoint, target)
        .await
        .map_err(|e| LinkError::Unreachable(format!("{e:#}")))?;
    let reply = tokio::time::timeout(HELLO_TIMEOUT, exchange(&connection, hello)).await;
    connection.close(0u32.into(), b"done");
    let reply = reply.map_err(|_| LinkError::Timeout)??;
    if !reply.ok {
        return Err(LinkError::Refused(reply.error.unwrap_or_else(|| {
            "the hub refused the pairing code".into()
        })));
    }
    reply
        .paired
        .ok_or_else(|| LinkError::Protocol("the hub's reply has no token".into()))
}

/// One request and its reply on a fresh stream.
async fn exchange(connection: &Connection, hello: &Hello) -> Result<Reply, LinkError> {
    let (mut send, recv) = connection
        .open_bi()
        .await
        .map_err(|e| LinkError::Unreachable(format!("cannot open a stream: {e}")))?;
    write_line(&mut send, hello)
        .await
        .map_err(|e| LinkError::Unreachable(format!("{e:#}")))?;
    let mut recv = BufReader::new(recv);
    let line = read_line(&mut recv)
        .await
        .map_err(|e| LinkError::Protocol(format!("{e:#}")))?;
    serde_json::from_str(&line)
        .map_err(|e| LinkError::Protocol(format!("the hub's reply is not JSON: {e}")))
}

async fn dial(endpoint: &Endpoint, target: &Target) -> Result<Connection> {
    tokio::time::timeout(DIAL_TIMEOUT, endpoint.connect(target.addr(), ALPN))
        .await
        .map_err(|_| anyhow!("timed out reaching the hub ({}s)", DIAL_TIMEOUT.as_secs()))?
        .map_err(|e| anyhow!("cannot reach the hub: {e}"))
}

fn direct(connection: &Connection) -> bool {
    connection
        .paths()
        .iter()
        .any(|path| path.is_selected() && path.is_ip())
}

/// Listens on `listen` and carries every local connection to the hub, presenting `token`.
/// Returns when the hub refuses the token (the caller exits), or with an error when the
/// local port cannot be opened.
pub async fn forward(
    target: Target,
    token: String,
    listen: SocketAddr,
    proxy: Option<String>,
    events: impl Fn(Event) + Send + Sync + 'static,
) -> Result<()> {
    forward_until(target, token, listen, proxy, CancellationToken::new(), events).await
}

/// Like [`forward`], but also stops cleanly and closes the iroh endpoint when `cancel` fires
/// (used by embedded mobile clients on app suspend/reconnect).
pub async fn forward_until(
    target: Target,
    token: String,
    listen: SocketAddr,
    proxy: Option<String>,
    cancel: CancellationToken,
    events: impl Fn(Event) + Send + Sync + 'static,
) -> Result<()> {
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    let port = listener.local_addr()?.port();
    let events: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(events);
    events(Event::Listening { port });
    let endpoint = bind(None, false, &target.network(proxy)).await?;
    let link = Arc::new(Link::new(endpoint, target, token, events));
    // Dial once now, so a hub that cannot be reached shows before the first request.
    let initial = link.clone();
    tokio::spawn(async move {
        let _ = initial.connection().await;
    });
    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => break,
            _ = link.revoked.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let Ok((tcp, _)) = accepted else { continue };
        let link = link.clone();
        tokio::spawn(async move { link.carry(tcp).await });
    }
    link.endpoint.close().await;
    Ok(())
}

pub(super) struct Link {
    pub(super) endpoint: Endpoint,
    target: Target,
    token: String,
    connection: Mutex<Option<Connection>>,
    /// Serializes `dial(...)` attempts (singleflight) without blocking `connection` slot readers.
    pub(super) dial_lock: Mutex<()>,
    events: Arc<dyn Fn(Event) + Send + Sync>,
    revoked: CancellationToken,
}

/// A stream the hub has answered on.
struct Tunnel {
    send: SendStream,
    recv: BufReader<RecvStream>,
    reply: Reply,
}

impl Link {
    pub(super) fn new(
        endpoint: Endpoint,
        target: Target,
        token: String,
        events: Arc<dyn Fn(Event) + Send + Sync>,
    ) -> Self {
        Self {
            endpoint,
            target,
            token,
            connection: Mutex::new(None),
            dial_lock: Mutex::new(()),
            events,
            revoked: CancellationToken::new(),
        }
    }

    /// Whether the connection slot is free to lock right now.
    #[cfg(test)]
    pub(super) fn slot_is_free(&self) -> bool {
        self.connection.try_lock().is_ok()
    }

    async fn live_connection(&self) -> Option<Connection> {
        let slot = self.connection.lock().await;
        slot.as_ref()
            .filter(|c| c.close_reason().is_none())
            .cloned()
    }

    /// The open connection, or a new one.
    pub(super) async fn connection(&self) -> Option<Connection> {
        if let Some(connection) = self.live_connection().await {
            return Some(connection);
        }
        let _dial = self.dial_lock.lock().await;
        if let Some(connection) = self.live_connection().await {
            return Some(connection);
        }
        match dial(&self.endpoint, &self.target).await {
            Ok(connection) => {
                {
                    let mut slot = self.connection.lock().await;
                    *slot = Some(connection.clone());
                }
                (self.events)(Event::Connected {
                    direct: direct(&connection),
                });
                self.watch_path(connection.clone());
                Some(connection)
            }
            Err(err) => {
                {
                    let mut slot = self.connection.lock().await;
                    *slot = None;
                }
                (self.events)(Event::Unreachable {
                    error: format!("{err:#}"),
                });
                None
            }
        }
    }

    fn watch_path(&self, connection: Connection) {
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut last = direct(&connection);
            loop {
                tokio::select! {
                    _ = connection.closed() => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                let now = direct(&connection);
                if now != last {
                    last = now;
                    events(Event::Path { direct: now });
                }
            }
        });
    }

    /// Drops `connection` from the slot, unless a newer one has replaced it.
    async fn forget_if_same(&self, connection: &Connection) {
        let mut slot = self.connection.lock().await;
        if slot
            .as_ref()
            .is_some_and(|c| c.stable_id() == connection.stable_id())
        {
            *slot = None;
        }
    }

    /// Presents the token on a new stream; the hub's reply, or `None` when the stream broke,
    /// stalled or answered garbage.
    async fn open_tunnel(&self, connection: &Connection) -> Option<Tunnel> {
        let hello = Hello::Tunnel {
            token: self.token.clone(),
        };
        let handshake = async {
            let (mut send, recv) = connection.open_bi().await.ok()?;
            write_line(&mut send, &hello).await.ok()?;
            let mut recv = BufReader::new(recv);
            let line = read_line(&mut recv).await.ok()?;
            let reply: Reply = serde_json::from_str(&line).ok()?;
            Some(Tunnel { send, recv, reply })
        };
        tokio::time::timeout(HELLO_TIMEOUT, handshake).await.ok()?
    }

    async fn carry(&self, mut tcp: TcpStream) {
        let Some(connection) = self.connection().await else {
            return;
        };
        let tunnel = match self.open_tunnel(&connection).await {
            Some(tunnel) => tunnel,
            None => {
                // The connection broke, stalled or answered garbage (e.g. a stale idle QUIC
                // socket): forget it, re-dial once, and retry before giving up.
                self.forget_if_same(&connection).await;
                let Some(fresh) = self.connection().await else {
                    return;
                };
                let Some(tunnel) = self.open_tunnel(&fresh).await else {
                    self.forget_if_same(&fresh).await;
                    return;
                };
                tunnel
            }
        };
        let Tunnel { send, recv, reply } = tunnel;
        if !reply.ok {
            if reply.code.as_deref() == Some("unauthorized") {
                (self.events)(Event::Unauthorized {
                    error: reply.error.unwrap_or_default(),
                });
                self.revoked.cancel();
            }
            return;
        }
        let mut pipe = tokio::io::join(recv, send);
        let _ = tokio::io::copy_bidirectional(&mut pipe, &mut tcp).await;
    }
}
