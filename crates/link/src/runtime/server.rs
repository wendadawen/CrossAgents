//! The hub's side: accepting connections and piping authorised `tunnel` streams to the hub.

use std::net::SocketAddr;
use std::path::Path;
use std::future::IntoFuture as _;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use iroh::endpoint::{RecvStream, SendStream};
use iroh::{Endpoint, SecretKey};
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use super::Gate;
use super::framing::{finish, read_line, write_line};
use crate::proto::{HELLO_TIMEOUT, Hello, Refusal, Reply};

/// Accepts connections until `cancel` fires, piping accepted `tunnel` streams to `hub`.
/// `cancel` also ends every handshake and open tunnel, not just the accept loop.
pub async fn serve(
    endpoint: Endpoint,
    hub: SocketAddr,
    gate: Arc<dyn Gate>,
    cancel: CancellationToken,
) {
    loop {
        let incoming = tokio::select! {
            _ = cancel.cancelled() => break,
            incoming = endpoint.accept() => incoming,
        };
        let Some(incoming) = incoming else { break };
        let gate = gate.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let accepting = match incoming.accept() {
                Ok(accepting) => accepting,
                Err(err) => {
                    tracing::debug!(error = %err, "link: incoming refused");
                    return;
                }
            };
            let connection = tokio::select! {
                _ = cancel.cancelled() => return,
                connection = accepting.into_future() => match connection {
                    Ok(connection) => connection,
                    Err(err) => {
                        tracing::debug!(error = %err, "link: handshake failed");
                        return;
                    }
                },
            };
            let peer = connection.remote_id();
            tracing::info!(%peer, "link: peer connected");
            loop {
                let stream = tokio::select! {
                    _ = cancel.cancelled() => {
                        connection.close(0u32.into(), b"hub stopping");
                        break;
                    }
                    stream = connection.accept_bi() => stream,
                };
                let Ok((send, recv)) = stream else { break };
                let gate = gate.clone();
                let cancel = cancel.clone();
                tokio::spawn(async move {
                    let served = tokio::select! {
                        _ = cancel.cancelled() => return,
                        served = stream_to_hub(send, recv, hub, gate.as_ref()) => served,
                    };
                    if let Err(err) = served {
                        tracing::debug!(%peer, error = %err, "link: stream ended");
                    }
                });
            }
            tracing::info!(%peer, "link: peer gone");
        });
    }
    endpoint.close().await;
}

async fn stream_to_hub(
    mut send: SendStream,
    recv: RecvStream,
    hub: SocketAddr,
    gate: &dyn Gate,
) -> Result<()> {
    let mut recv = BufReader::new(recv);
    let line = tokio::time::timeout(HELLO_TIMEOUT, read_line(&mut recv))
        .await
        .map_err(|_| anyhow!("no hello"))??;
    let hello: Hello = match serde_json::from_str(&line) {
        Ok(hello) => hello,
        Err(err) => {
            refuse(
                &mut send,
                Refusal::new("bad_request", format!("bad hello: {err}")),
            )
            .await;
            return Ok(());
        }
    };
    match hello {
        Hello::Redeem { secret, name, os } => {
            let reply = match gate.redeem(&secret, &name, os.as_deref()).await {
                Ok(paired) => Reply::paired(paired),
                Err(refusal) => Reply::refusal(refusal),
            };
            write_line(&mut send, &reply).await?;
            finish(&mut send).await;
            Ok(())
        }
        Hello::Tunnel { token } => {
            if let Err(refusal) = gate.tunnel(&token).await {
                refuse(&mut send, refusal).await;
                return Ok(());
            }
            let mut tcp = match TcpStream::connect(hub).await {
                Ok(tcp) => tcp,
                Err(err) => {
                    refuse(
                        &mut send,
                        Refusal::new("unavailable", format!("the hub does not answer: {err}")),
                    )
                    .await;
                    return Ok(());
                }
            };
            write_line(&mut send, &Reply::accepted()).await?;
            let mut pipe = tokio::io::join(recv, send);
            tokio::io::copy_bidirectional(&mut pipe, &mut tcp).await?;
            Ok(())
        }
    }
}

async fn refuse(send: &mut SendStream, refusal: Refusal) {
    tracing::info!(code = refusal.code, why = %refusal.message, "link: stream refused");
    if write_line(send, &Reply::refusal(refusal)).await.is_ok() {
        finish(send).await;
    }
}

/// Reads the hub's secret key from `path`, or makes one and writes it there (readable by the
/// owner alone).
pub fn load_or_create_key(path: &Path) -> Result<SecretKey> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Err(err) = restrict_to_owner(path) {
            tracing::warn!(path = %path.display(), error = %err, "link: cannot restrict the key file");
        }
        return text
            .trim()
            .parse::<SecretKey>()
            .map_err(|e| anyhow!("{} is not a key: {e}", path.display()));
    }
    let key = SecretKey::generate();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("partial");
    let hex: String = key.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    write_owner_only(&partial, hex.as_bytes())?;
    std::fs::rename(&partial, path)?;
    Ok(key)
}

/// Writes a fresh file only the owner can read, from its first byte on.
fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Takes group/other access away from a key file an older version left readable.
fn restrict_to_owner(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
