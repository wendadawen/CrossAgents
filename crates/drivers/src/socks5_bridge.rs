//! Loopback HTTP-to-SOCKS5 bridge for CLIs and HTTP clients that do not natively speak `socks5://`
//! (e.g. Claude Code CLI sends HTTP `CONNECT` even when `HTTPS_PROXY=socks5://...` is set).
//!
//! Each distinct upstream SOCKS5 proxy gets one lazily spawned `127.0.0.1:<port>` listener protected
//! by a per-bridge random HTTP Basic auth credential (`http://ca:<token>@127.0.0.1:<port>`), so
//! child processes get an authenticated `http://` proxy URL while all upstream traffic still leaves
//! strictly through the configured SOCKS5 server (with zero direct fallback).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_core::CoreError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::process::{
    ProxyUrl, effective_proxy_url, explicit_proxy_env, is_proxy_env_key, is_socks_proxy_url,
    redact_proxy_url, socks5_connect,
};

const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 16 * 1024;

#[derive(Clone)]
struct UpstreamSocks5 {
    host: String,
    port: u16,
    auth: Option<String>,
}

struct BridgeEntry {
    local_url: String,
    task: tokio::task::JoinHandle<()>,
}

static BRIDGES: LazyLock<Mutex<HashMap<String, BridgeEntry>>> = LazyLock::new(Default::default);

/// Returns a local authenticated `http://ca:<token>@127.0.0.1:<port>` bridge URL when `raw`
/// names a SOCKS5/SOCKS proxy, or returns the trimmed `raw` unchanged otherwise.
pub async fn resolve_cli_proxy(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let looks_like_socks = lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
        || lower.starts_with("socks://")
        || is_socks_proxy_url(trimmed);
    if !looks_like_socks {
        return Ok(trimmed.to_owned());
    }
    let parsed = ProxyUrl::parse(trimmed).ok_or_else(|| {
        CoreError::Agent(format!(
            "invalid SOCKS5 proxy address {:?}; refusing bare-IP direct fallback",
            redact_proxy_url(trimmed)
        ))
    })?;
    if !matches!(parsed.scheme.as_str(), "socks5" | "socks5h" | "socks") {
        return Ok(parsed.url);
    }

    let mut bridges = BRIDGES.lock().await;
    if let Some(entry) = bridges.get(&parsed.url)
        && !entry.task.is_finished()
    {
        return Ok(entry.local_url.clone());
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|err| {
        CoreError::Agent(format!(
            "cannot start local HTTP-to-SOCKS5 bridge for {}: {err}",
            parsed.redacted_url()
        ))
    })?;
    let port = listener
        .local_addr()
        .map_err(|err| CoreError::Agent(format!("cannot read bridge port: {err}")))?
        .port();

    let token = uuid::Uuid::new_v4().simple().to_string();
    let expected_auth = Arc::new(format!("Basic {}", STANDARD.encode(format!("ca:{token}"))));
    let local_url = format!("http://ca:{token}@127.0.0.1:{port}");
    let upstream = UpstreamSocks5 {
        host: parsed.host.clone(),
        port: parsed.port,
        auth: parsed.auth.clone(),
    };
    let redacted = parsed.redacted_url();

    let task = tokio::spawn(async move {
        tracing::debug!(port, upstream = %redacted, "HTTP-to-SOCKS5 loopback bridge started");
        loop {
            match listener.accept().await {
                Ok((stream, _peer)) => {
                    let upstream = upstream.clone();
                    let expected_auth = expected_auth.clone();
                    tokio::spawn(async move {
                        handle_client(stream, upstream, expected_auth).await;
                    });
                }
                Err(err) => {
                    tracing::warn!(port, error = %err, "HTTP-to-SOCKS5 bridge accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    });

    bridges.insert(
        parsed.url,
        BridgeEntry {
            local_url: local_url.clone(),
            task,
        },
    );
    Ok(local_url)
}

/// Convenience wrapper for `Option<&str>` proxy settings.
pub async fn resolve_optional_proxy(proxy: Option<&str>) -> Result<Option<String>, CoreError> {
    let Some(raw) = proxy.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(resolve_cli_proxy(raw).await?))
}

/// Rewrites any `socks5://` / `socks5h://` / `socks://` entries in `env` to local authenticated
/// HTTP CONNECT bridge URLs so every vendor CLI works seamlessly through SOCKS5 proxies. Also bridges
/// inherited/system SOCKS5 proxies when `env` sets no proxy keys and is not configured for `"direct"`.
pub async fn rewrite_proxy_env(env: &mut Vec<(String, String)>) -> Result<(), CoreError> {
    if env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY"))
        .is_some_and(|(_, val)| val.trim() == "*")
    {
        return Ok(());
    }
    if env
        .iter()
        .rev()
        .find(|(key, _)| is_proxy_env_key(key))
        .is_some_and(|(_, val)| val.is_empty())
    {
        return Ok(());
    }

    let mut saw_proxy_key = false;
    let mut cache: HashMap<String, String> = HashMap::new();
    for (key, value) in env.iter_mut() {
        if !is_proxy_env_key(key) {
            continue;
        }
        saw_proxy_key = true;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resolved = if let Some(hit) = cache.get(trimmed) {
            hit.clone()
        } else {
            let bridged = resolve_cli_proxy(trimmed).await?;
            cache.insert(trimmed.to_owned(), bridged.clone());
            bridged
        };
        *value = resolved;
    }

    if !saw_proxy_key
        && let Some(sys) = effective_proxy_url(&[])
        && is_socks_proxy_url(&sys)
    {
        let bridged = resolve_cli_proxy(&sys).await?;
        let has_no_proxy = env.iter().any(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"));
        for (k, v) in explicit_proxy_env(Some(&bridged)) {
            if has_no_proxy && k.eq_ignore_ascii_case("NO_PROXY") {
                continue;
            }
            env.push((k, v));
        }
    }
    Ok(())
}

async fn connect_upstream(
    upstream: &UpstreamSocks5,
    dst_host: &str,
    dst_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = tokio::time::timeout(
        UPSTREAM_TIMEOUT,
        TcpStream::connect((upstream.host.as_str(), upstream.port)),
    )
    .await
    .map_err(|_| "upstream SOCKS5 connect timed out".to_owned())?
    .map_err(|err| err.to_string())?;
    tokio::time::timeout(
        UPSTREAM_TIMEOUT,
        socks5_connect(&mut stream, upstream.auth.as_deref(), dst_host, dst_port),
    )
    .await
    .map_err(|_| "upstream SOCKS5 handshake timed out".to_owned())??;
    Ok(stream)
}

async fn handle_client(
    mut client: TcpStream,
    upstream: UpstreamSocks5,
    expected_auth: Arc<String>,
) {
    let mut buf = Vec::with_capacity(2048);
    let read_result = tokio::time::timeout(HEADER_TIMEOUT, async {
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(end) = find_header_end(&buf) {
                return Ok::<Option<usize>, std::io::Error>(Some(end));
            }
            if buf.len() >= MAX_HEADER_BYTES {
                return Ok(None);
            }
            let n = client.read(&mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            let take = n.min(MAX_HEADER_BYTES - buf.len());
            buf.extend_from_slice(&chunk[..take]);
        }
    })
    .await;

    let header_end = match read_result {
        Ok(Ok(Some(end))) => end,
        _ => {
            if !buf.is_empty() {
                let _ = client
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                    .await;
            }
            return;
        }
    };
    let Ok(head_str) = std::str::from_utf8(&buf[..header_end]) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let leftover = &buf[header_end + 4..];

    let mut lines = head_str.split("\r\n");
    let Some(request_line) = lines.next() else {
        return;
    };
    let mut parts = request_line.split_ascii_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }

    let headers: Vec<&str> = lines.filter(|l| !l.is_empty()).collect();
    let authorized = headers.iter().any(|line| {
        line.split_once(':').is_some_and(|(name, val)| {
            name.trim().eq_ignore_ascii_case("Proxy-Authorization")
                && val.trim() == expected_auth.as_str()
        })
    });
    if !authorized {
        let _ = client
            .write_all(
                b"HTTP/1.1 407 Proxy Authentication Required\r\n\
                  Proxy-Authenticate: Basic realm=\"crossagents\"\r\n\
                  Connection: close\r\n\r\n",
            )
            .await;
        return;
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((dst_host, dst_port)) = parse_host_port(target, 443) else {
            let _ = client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return;
        };
        let Ok(mut up) = connect_upstream(&upstream, &dst_host, dst_port).await else {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return;
        };
        if client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        if !leftover.is_empty() && up.write_all(leftover).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        return;
    }

    let host_header = headers.iter().find_map(|line| {
        let (name, val) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("Host")
            .then_some(val.trim())
    });
    let Some((dst_host, dst_port, path)) = parse_http_forward_target(target, host_header) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let Ok(mut up) = connect_upstream(&upstream, &dst_host, dst_port).await else {
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };

    let mut forward = format!("{method} {path} {version}\r\n");
    for line in &headers {
        let name = line.split_once(':').map_or("", |(n, _)| n.trim());
        if name.eq_ignore_ascii_case("Proxy-Authorization")
            || name.eq_ignore_ascii_case("Proxy-Connection")
            || name.eq_ignore_ascii_case("Connection")
        {
            continue;
        }
        forward.push_str(line);
        forward.push_str("\r\n");
    }
    forward.push_str("Connection: close\r\n\r\n");
    if up.write_all(forward.as_bytes()).await.is_err() {
        return;
    }
    if !leftover.is_empty() && up.write_all(leftover).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn strip_http_scheme(target: &str) -> Option<&str> {
    let prefix = target.get(..7)?;
    prefix.eq_ignore_ascii_case("http://").then(|| &target[7..])
}

fn parse_http_forward_target(
    target: &str,
    host_header: Option<&str>,
) -> Option<(String, u16, String)> {
    if let Some(rest) = strip_http_scheme(target) {
        let (authority, path) = match rest.find(['/', '?']) {
            Some(idx) if rest.as_bytes()[idx] == b'?' => (&rest[..idx], format!("/{}", &rest[idx..])),
            Some(idx) => (&rest[..idx], rest[idx..].to_owned()),
            None => (rest, "/".to_owned()),
        };
        let (host, port) = parse_host_port(authority, 80)?;
        Some((host, port, path))
    } else {
        let (host, port) = parse_host_port(host_header?, 80)?;
        let path = if target.is_empty() {
            "/".to_owned()
        } else {
            target.to_owned()
        };
        Some((host, port, path))
    }
}

fn parse_host_port(raw: &str, default_port: u16) -> Option<(String, u16)> {
    let authority = raw.trim();
    if authority.is_empty() || authority.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let authority = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse::<u16>().ok()?,
                None if after.is_empty() => default_port,
                None => return None,
            };
            (host.to_owned(), port)
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => {
                let parsed = port.parse::<u16>().ok()?;
                (host.to_owned(), parsed)
            }
            Some(_) => return None,
            None => (authority.to_owned(), default_port),
        },
    };
    if host.is_empty()
        || host
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b < 0x20 || b == 0x7f)
    {
        return None;
    }
    Some((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connect_relays_through_authenticated_socks5_and_rejects_bad_auth() {
        // 1. Mock upstream SOCKS5 server validating RFC 1929 auth ("bob"/"s3cr3t") and target.
        let socks_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let socks_addr = socks_listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = socks_listener.accept().await.unwrap();
            let mut greet = [0u8; 4];
            stream.read_exact(&mut greet).await.unwrap();
            assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
            stream.write_all(&[0x05, 0x02]).await.unwrap();

            let mut auth_head = [0u8; 2];
            stream.read_exact(&mut auth_head).await.unwrap();
            assert_eq!(auth_head[0], 0x01);
            let mut user = vec![0u8; usize::from(auth_head[1])];
            stream.read_exact(&mut user).await.unwrap();
            assert_eq!(user, b"bob");
            let mut plen = [0u8; 1];
            stream.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; usize::from(plen[0])];
            stream.read_exact(&mut pass).await.unwrap();
            assert_eq!(pass, b"s3cr3t");
            stream.write_all(&[0x01, 0x00]).await.unwrap();

            let mut req_head = [0u8; 5];
            stream.read_exact(&mut req_head).await.unwrap();
            assert_eq!(&req_head[..4], &[0x05, 0x01, 0x00, 0x03]);
            let mut host = vec![0u8; usize::from(req_head[4])];
            stream.read_exact(&mut host).await.unwrap();
            assert_eq!(host, b"api.anthropic.com");
            let mut port_buf = [0u8; 2];
            stream.read_exact(&mut port_buf).await.unwrap();
            assert_eq!(u16::from_be_bytes(port_buf), 443);

            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                .await
                .unwrap();

            let mut ping = [0u8; 4];
            stream.read_exact(&mut ping).await.unwrap();
            assert_eq!(&ping, b"PING");
            stream.write_all(b"PONG").await.unwrap();
        });

        let bridge_url = resolve_cli_proxy(&format!("socks5://bob:s3cr3t@{socks_addr}"))
            .await
            .unwrap();
        let parsed_bridge = ProxyUrl::parse(&bridge_url).unwrap();
        assert_eq!(parsed_bridge.scheme, "http");
        assert_eq!(parsed_bridge.host, "127.0.0.1");
        let auth_hdr = format!(
            "Basic {}",
            STANDARD.encode(parsed_bridge.auth.as_deref().unwrap())
        );

        // Calling again with identical SOCKS5 URL reuses the same loopback listener.
        assert_eq!(
            resolve_cli_proxy(&format!("socks5://bob:s3cr3t@{socks_addr}"))
                .await
                .unwrap(),
            bridge_url
        );

        // Missing Proxy-Authorization must receive 407 before touching upstream.
        let mut unauth = TcpStream::connect(("127.0.0.1", parsed_bridge.port))
            .await
            .unwrap();
        unauth
            .write_all(b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n")
            .await
            .unwrap();
        let mut reply = [0u8; 256];
        let n = unauth.read(&mut reply).await.unwrap();
        assert!(
            String::from_utf8_lossy(&reply[..n]).starts_with("HTTP/1.1 407 "),
            "{}",
            String::from_utf8_lossy(&reply[..n])
        );

        // Authorized CONNECT tunnels bidirectionally through the SOCKS5 upstream.
        let mut client = TcpStream::connect(("127.0.0.1", parsed_bridge.port))
            .await
            .unwrap();
        let req = format!(
            "CONNECT api.anthropic.com:443 HTTP/1.1\r\n\
             Host: api.anthropic.com:443\r\n\
             Proxy-Authorization: {auth_hdr}\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut ok_buf = vec![0u8; 128];
        let mut total = 0;
        while find_header_end(&ok_buf[..total]).is_none() {
            let read_n = client.read(&mut ok_buf[total..]).await.unwrap();
            assert!(read_n > 0);
            total += read_n;
        }
        assert!(
            String::from_utf8_lossy(&ok_buf[..total])
                .starts_with("HTTP/1.1 200 Connection Established")
        );

        client.write_all(b"PING").await.unwrap();
        let mut pong = [0u8; 4];
        client.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"PONG");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rewrite_proxy_env_bridges_socks_and_preserves_direct_and_http() {
        let mut env = vec![
            (
                "HTTPS_PROXY".to_owned(),
                "socks5://user:pass@127.0.0.1:31080".to_owned(),
            ),
            (
                "ALL_PROXY".to_owned(),
                "socks5://user:pass@127.0.0.1:31080".to_owned(),
            ),
            ("NO_PROXY".to_owned(), "localhost,127.0.0.1,::1".to_owned()),
        ];
        rewrite_proxy_env(&mut env).await.unwrap();
        assert!(env[0].1.starts_with("http://ca:"));
        assert_eq!(env[0].1, env[1].1);

        let mut http_env = vec![("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned())];
        rewrite_proxy_env(&mut http_env).await.unwrap();
        assert_eq!(http_env[0].1, "http://127.0.0.1:7890");

        let mut direct_env = vec![
            ("HTTPS_PROXY".to_owned(), String::new()),
            ("NO_PROXY".to_owned(), "*".to_owned()),
        ];
        rewrite_proxy_env(&mut direct_env).await.unwrap();
        assert!(direct_env[0].1.is_empty());
        assert_eq!(direct_env[1].1, "*");
    }
}
