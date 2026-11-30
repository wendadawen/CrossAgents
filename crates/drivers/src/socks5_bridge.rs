//! Loopback HTTP egress gateway for CLIs and HTTP clients that either do not natively speak
//! `socks5://` (e.g. Claude, Codex, Cursor, CodeBuddy, Qoder) or use an authenticated `http://`
//! upstream whose real credentials must stay inside memory rather than leaking into child
//! process environments, `Bash` subshells, logs, or `runtime-host` spec files.
//!
//! Each distinct upstream proxy gets one lazily spawned `127.0.0.1:<port>` listener protected by
//! a per-bridge random HTTP Basic auth credential (`http://ca:<token>@127.0.0.1:<port>`), with
//! LRU eviction when the bridge table grows large.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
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
    proxy_auth_header, redact_proxy_url, socks5_connect,
};

const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BRIDGES: usize = 64;

#[derive(Clone)]
enum Upstream {
    Socks5 {
        host: String,
        port: u16,
        auth: Option<String>,
    },
    Http {
        host: String,
        port: u16,
        auth_header: String,
    },
}

struct BridgeEntry {
    local_url: String,
    task: tokio::task::JoinHandle<()>,
    last_used: Arc<AtomicU64>,
}

static BRIDGES: LazyLock<Mutex<HashMap<String, BridgeEntry>>> = LazyLock::new(Default::default);
static TICK: AtomicU64 = AtomicU64::new(1);

fn next_tick() -> u64 {
    TICK.fetch_add(1, Ordering::Relaxed)
}

fn canonical_bridge_key(parsed: &ProxyUrl) -> String {
    let host_part = if parsed.host.contains(':') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    let scheme = match parsed.scheme.as_str() {
        "socks5" | "socks5h" | "socks" => "socks5",
        other => other,
    };
    match &parsed.auth {
        Some(creds) => format!("{scheme}://{creds}@{host_part}:{}", parsed.port),
        None => format!("{scheme}://{host_part}:{}", parsed.port),
    }
}

/// Returns a local authenticated `http://ca:<token>@127.0.0.1:<port>` gateway URL when `raw`
/// names a SOCKS5/SOCKS proxy or an authenticated `http://user:pass@` proxy. Unauthenticated
/// `http://host:port` and `"direct"` pass through unchanged, and invalid URLs fail closed.
pub async fn resolve_cli_proxy(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Agent(
            "empty proxy address; refusing bare-IP direct fallback".to_owned(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("direct") {
        return Ok("direct".to_owned());
    }
    let parsed = ProxyUrl::parse(trimmed).ok_or_else(|| {
        CoreError::Agent(format!(
            "invalid proxy address {:?}; refusing bare-IP direct fallback",
            redact_proxy_url(trimmed)
        ))
    })?;
    // The gateway speaks SOCKS5 only. A SOCKS4 URL handed to the CLI as-is is up to the CLI
    // to honour or ignore, and an ignored proxy is a direct connection: refuse it here.
    if matches!(parsed.scheme.as_str(), "socks4" | "socks4a") {
        return Err(CoreError::Agent(format!(
            "SOCKS4 proxy {} is not supported; use socks5:// or http:// (refusing to hand it to the CLI, which may fall back to a direct connection)",
            parsed.redacted_url()
        )));
    }
    let upstream = if matches!(parsed.scheme.as_str(), "socks5" | "socks5h" | "socks") {
        Upstream::Socks5 {
            host: parsed.host.clone(),
            port: parsed.port,
            auth: parsed.auth.clone(),
        }
    } else if parsed.scheme == "http" && parsed.auth.is_some() {
        Upstream::Http {
            host: parsed.host.clone(),
            port: parsed.port,
            auth_header: proxy_auth_header(parsed.auth.as_deref()),
        }
    } else {
        return Ok(parsed.url);
    };

    let cache_key = canonical_bridge_key(&parsed);
    let mut bridges = BRIDGES.lock().await;
    if let Some(entry) = bridges.get(&cache_key)
        && !entry.task.is_finished()
    {
        entry.last_used.store(next_tick(), Ordering::Relaxed);
        return Ok(entry.local_url.clone());
    }

    bridges.retain(|_, entry| !entry.task.is_finished());
    while bridges.len() >= MAX_BRIDGES {
        let Some(oldest_key) = bridges
            .iter()
            .min_by_key(|(_, entry)| entry.last_used.load(Ordering::Relaxed))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        if let Some(removed) = bridges.remove(&oldest_key) {
            removed.task.abort();
        }
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|err| {
        CoreError::Agent(format!(
            "cannot start local egress gateway for {}: {err}",
            parsed.redacted_url()
        ))
    })?;
    let port = listener
        .local_addr()
        .map_err(|err| CoreError::Agent(format!("cannot read gateway port: {err}")))?
        .port();

    let token = uuid::Uuid::new_v4().simple().to_string();
    let expected_b64 = Arc::new(STANDARD.encode(format!("ca:{token}")));
    let local_url = format!("http://ca:{token}@127.0.0.1:{port}");
    let redacted = parsed.redacted_url();
    let last_used = Arc::new(AtomicU64::new(next_tick()));
    let activity = last_used.clone();

    let task = tokio::spawn(async move {
        tracing::debug!(port, upstream = %redacted, "local egress gateway started");
        loop {
            match listener.accept().await {
                Ok((stream, _peer)) => {
                    activity.store(next_tick(), Ordering::Relaxed);
                    let upstream = upstream.clone();
                    let expected_b64 = expected_b64.clone();
                    tokio::spawn(async move {
                        handle_client(stream, upstream, expected_b64).await;
                    });
                }
                Err(err) => {
                    tracing::warn!(port, error = %err, "local egress gateway accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    });

    bridges.insert(
        cache_key,
        BridgeEntry {
            local_url: local_url.clone(),
            task,
            last_used,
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

fn compact_shadowed_proxy_keys(env: &mut Vec<(String, String)>) {
    let keep_idx = {
        let mut keep_idx = vec![true; env.len()];
        let mut seen_keys: Vec<&str> = Vec::new();
        for (idx, (key, _)) in env.iter().enumerate().rev() {
            if !is_proxy_env_key(key) {
                continue;
            }
            if seen_keys.iter().any(|seen| *seen == key.as_str()) {
                keep_idx[idx] = false;
            } else {
                seen_keys.push(key.as_str());
            }
        }
        keep_idx
    };
    let mut i = 0;
    env.retain(|_| {
        let keep = keep_idx[i];
        i += 1;
        keep
    });
}

fn needs_gateway(raw: &str) -> bool {
    is_socks_proxy_url(raw)
        || ProxyUrl::parse(raw).is_some_and(|p| p.scheme == "http" && p.auth.is_some())
}

/// Rewrites SOCKS5 and authenticated HTTP proxy entries in `env` to local authenticated HTTP
/// gateway URLs so vendor CLIs work uniformly without exposing real upstream passwords. Also
/// bridges inherited/system SOCKS5 or authenticated HTTP proxies when `env` sets no proxy keys
/// and is not configured for `"direct"`.
pub async fn rewrite_proxy_env(env: &mut Vec<(String, String)>) -> Result<(), CoreError> {
    if env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY"))
        .is_some_and(|(_, val)| val.trim() == "*")
    {
        return Ok(());
    }

    compact_shadowed_proxy_keys(env);

    let saw_proxy_key = env.iter().any(|(key, _)| is_proxy_env_key(key));
    let any_non_empty = env
        .iter()
        .any(|(key, val)| is_proxy_env_key(key) && !val.trim().is_empty());
    if saw_proxy_key && !any_non_empty {
        return Ok(());
    }

    let mut cache: HashMap<String, String> = HashMap::new();
    for (key, value) in env.iter_mut() {
        if !is_proxy_env_key(key) {
            continue;
        }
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

    if !saw_proxy_key {
        let inherited = effective_proxy_url(&[])
            .filter(|u| needs_gateway(u))
            .or_else(|| {
                ["ALL_PROXY", "all_proxy"].iter().find_map(|key| {
                    std::env::var(key)
                        .ok()
                        .map(|v| v.trim().to_owned())
                        .filter(|v| !v.is_empty() && needs_gateway(v))
                })
            });
        if let Some(sys) = inherited {
            let bridged = resolve_cli_proxy(&sys).await?;
            let has_no_proxy = env.iter().any(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"));
            for (k, v) in explicit_proxy_env(Some(&bridged)) {
                if has_no_proxy && k.eq_ignore_ascii_case("NO_PROXY") {
                    continue;
                }
                env.push((k, v));
            }
        }
    }
    Ok(())
}

async fn read_upstream_head(stream: &mut TcpStream) -> Result<(Vec<u8>, usize), String> {
    let mut buf = Vec::with_capacity(512);
    tokio::time::timeout(UPSTREAM_TIMEOUT, async {
        let mut chunk = [0u8; 1024];
        loop {
            if let Some(end) = find_header_end(&buf) {
                return Ok::<(Vec<u8>, usize), String>((buf, end));
            }
            if buf.len() >= MAX_HEADER_BYTES {
                return Err("upstream HTTP response header too large".to_owned());
            }
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("upstream HTTP proxy closed connection".to_owned());
            }
            let take = n.min(MAX_HEADER_BYTES - buf.len());
            buf.extend_from_slice(&chunk[..take]);
        }
    })
    .await
    .map_err(|_| "upstream HTTP CONNECT timed out".to_owned())?
}

async fn connect_http_tunnel(
    host: &str,
    port: u16,
    auth_header: &str,
    dst_host: &str,
    dst_port: u16,
) -> Result<(TcpStream, Vec<u8>), String> {
    let mut stream = tokio::time::timeout(UPSTREAM_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| "upstream HTTP proxy connect timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    let host_part = if dst_host.contains(':') && !dst_host.starts_with('[') {
        format!("[{dst_host}]")
    } else {
        dst_host.to_owned()
    };
    let req = format!(
        "CONNECT {host_part}:{dst_port} HTTP/1.1\r\n\
         Host: {host_part}:{dst_port}\r\n\
         {auth_header}Proxy-Connection: Keep-Alive\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let (buf, head_end) = read_upstream_head(&mut stream).await?;
    let status_line = std::str::from_utf8(&buf[..head_end])
        .ok()
        .and_then(|s| s.lines().next())
        .unwrap_or_default();
    let code = status_line
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok());
    if !code.is_some_and(|c| (200..300).contains(&c)) {
        return Err(format!("upstream HTTP CONNECT refused: {status_line}"));
    }
    let leftover = buf[head_end + 4..].to_vec();
    Ok((stream, leftover))
}

fn is_basic_auth_match(header_val: &str, expected_b64: &str) -> bool {
    let trimmed = header_val.trim();
    let Some((scheme, token)) = trimmed.split_once(char::is_whitespace) else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Basic") && token.trim() == expected_b64
}

async fn connect_socks_upstream(
    host: &str,
    port: u16,
    auth: Option<&str>,
    dst_host: &str,
    dst_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = tokio::time::timeout(UPSTREAM_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| "upstream SOCKS5 connect timed out".to_owned())?
        .map_err(|err| err.to_string())?;
    tokio::time::timeout(
        UPSTREAM_TIMEOUT,
        socks5_connect(&mut stream, auth, dst_host, dst_port),
    )
    .await
    .map_err(|_| "upstream SOCKS5 handshake timed out".to_owned())??;
    Ok(stream)
}

async fn handle_client(mut client: TcpStream, upstream: Upstream, expected_b64: Arc<String>) {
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
                && is_basic_auth_match(val, expected_b64.as_str())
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
        let (mut up, up_leftover) = match &upstream {
            Upstream::Socks5 { host, port, auth } => {
                match connect_socks_upstream(host, *port, auth.as_deref(), &dst_host, dst_port)
                    .await
                {
                    Ok(stream) => (stream, Vec::new()),
                    Err(_) => {
                        let _ = client
                            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                }
            }
            Upstream::Http {
                host,
                port,
                auth_header,
            } => match connect_http_tunnel(host, *port, auth_header, &dst_host, dst_port).await {
                Ok(pair) => pair,
                Err(_) => {
                    let _ = client
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }
            },
        };
        if client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        if !up_leftover.is_empty() && client.write_all(&up_leftover).await.is_err() {
            return;
        }
        if !leftover.is_empty() && up.write_all(leftover).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        return;
    }

    let has_upgrade = headers.iter().any(|line| {
        line.split_once(':')
            .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("Upgrade"))
    });

    match &upstream {
        Upstream::Http {
            host,
            port,
            auth_header,
        } => {
            let Ok(mut up) =
                tokio::time::timeout(UPSTREAM_TIMEOUT, TcpStream::connect((host.as_str(), *port)))
                    .await
                    .map_err(|_| ())
                    .and_then(|r| r.map_err(|_| ()))
            else {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                    .await;
                return;
            };
            let mut forward = format!("{method} {target} {version}\r\n{auth_header}");
            for line in &headers {
                let name = line.split_once(':').map_or("", |(n, _)| n.trim());
                if name.eq_ignore_ascii_case("Proxy-Authorization")
                    || name.eq_ignore_ascii_case("Proxy-Connection")
                    || (!has_upgrade && name.eq_ignore_ascii_case("Connection"))
                {
                    continue;
                }
                forward.push_str(line);
                forward.push_str("\r\n");
            }
            if !has_upgrade {
                forward.push_str("Connection: close\r\n");
            }
            forward.push_str("\r\n");
            if up.write_all(forward.as_bytes()).await.is_err() {
                return;
            }
            if !leftover.is_empty() && up.write_all(leftover).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        }
        Upstream::Socks5 { host, port, auth } => {
            if has_https_scheme(target) {
                let _ = client
                    .write_all(b"HTTP/1.1 501 Not Implemented\r\nConnection: close\r\n\r\n")
                    .await;
                return;
            }
            let host_header = headers.iter().find_map(|line| {
                let (name, val) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("Host")
                    .then_some(val.trim())
            });
            let Some((dst_host, dst_port, path)) = parse_http_forward_target(target, host_header)
            else {
                let _ = client
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                    .await;
                return;
            };
            let Ok(mut up) =
                connect_socks_upstream(host, *port, auth.as_deref(), &dst_host, dst_port).await
            else {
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
                    || (!has_upgrade && name.eq_ignore_ascii_case("Connection"))
                {
                    continue;
                }
                forward.push_str(line);
                forward.push_str("\r\n");
            }
            if !has_upgrade {
                forward.push_str("Connection: close\r\n");
            }
            forward.push_str("\r\n");
            if up.write_all(forward.as_bytes()).await.is_err() {
                return;
            }
            if !leftover.is_empty() && up.write_all(leftover).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut up).await;
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn has_https_scheme(target: &str) -> bool {
    target
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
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
            Some(idx) if rest.as_bytes()[idx] == b'?' => {
                (&rest[..idx], format!("/{}", &rest[idx..]))
            }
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
    async fn socks4_upstream_fails_closed_instead_of_reaching_the_cli_unbridged() {
        // Accepted by `normalize_proxy_url`, but the gateway cannot speak it: the session must
        // fail rather than pass the URL to a CLI that may go direct when it does not know it.
        for raw in ["socks4://127.0.0.1:1080", "socks4a://127.0.0.1:1080"] {
            let err = resolve_cli_proxy(raw).await.expect_err(raw);
            assert!(err.to_string().contains("SOCKS4"), "{err}");
        }
        let mut env = vec![
            (
                "HTTPS_PROXY".to_owned(),
                "socks4://user:pw-secret@127.0.0.1:1080".to_owned(),
            ),
            (
                "HTTP_PROXY".to_owned(),
                "socks4://user:pw-secret@127.0.0.1:1080".to_owned(),
            ),
        ];
        let err = rewrite_proxy_env(&mut env)
            .await
            .expect_err("socks4 env must not pass");
        assert!(!err.to_string().contains("pw-secret"), "{err}");
        // The supported schemes keep their behaviour: http passes through, socks5 is bridged.
        assert_eq!(
            resolve_cli_proxy("http://127.0.0.1:7890").await.unwrap(),
            "http://127.0.0.1:7890"
        );
        assert!(
            resolve_cli_proxy("socks5://127.0.0.1:1080")
                .await
                .unwrap()
                .starts_with("http://ca:")
        );
    }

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
            .write_all(
                b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n",
            )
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

        // Shadowed system socks5:// followed by an explicit local HTTP proxy compacts the
        // shadowed entry away instead of spinning up a SOCKS5 bridge.
        let mut shadowed_env = vec![
            ("HTTPS_PROXY".to_owned(), "socks5://127.0.0.1:1".to_owned()),
            ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ];
        rewrite_proxy_env(&mut shadowed_env).await.unwrap();
        assert_eq!(shadowed_env.len(), 1);
        assert_eq!(shadowed_env[0].1, "http://127.0.0.1:7890");
    }

    #[tokio::test]
    async fn authenticated_http_upstream_is_bridged_and_hides_real_password() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let up_addr = upstream.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut req = [0u8; 1024];
            let n = stream.read(&mut req).await.unwrap();
            let text = String::from_utf8_lossy(&req[..n]);
            let expected = format!(
                "Proxy-Authorization: Basic {}\r\n",
                STANDARD.encode(b"alice:top-secret")
            );
            assert!(
                text.starts_with("CONNECT api.openai.com:443 HTTP/1.1"),
                "{text}"
            );
            assert!(text.contains(&expected), "{text}");
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut ping = [0u8; 4];
            stream.read_exact(&mut ping).await.unwrap();
            assert_eq!(&ping, b"PING");
            stream.write_all(b"PONG").await.unwrap();
        });

        let bridge_url = resolve_cli_proxy(&format!("http://alice:top-secret@{up_addr}"))
            .await
            .unwrap();
        assert!(bridge_url.starts_with("http://ca:"), "{bridge_url}");
        assert!(!bridge_url.contains("top-secret"));
        let parsed = ProxyUrl::parse(&bridge_url).unwrap();
        let auth_hdr = format!("basic {}", STANDARD.encode(parsed.auth.as_deref().unwrap()));

        let mut client = TcpStream::connect(("127.0.0.1", parsed.port))
            .await
            .unwrap();
        let req = format!(
            "CONNECT api.openai.com:443 HTTP/1.1\r\nHost: api.openai.com:443\r\nProxy-Authorization: {auth_hdr}\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut ok_buf = vec![0u8; 128];
        let mut total = 0;
        while find_header_end(&ok_buf[..total]).is_none() {
            total += client.read(&mut ok_buf[total..]).await.unwrap();
        }
        assert!(String::from_utf8_lossy(&ok_buf[..total]).starts_with("HTTP/1.1 200"));
        client.write_all(b"PING").await.unwrap();
        let mut pong = [0u8; 4];
        client.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"PONG");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn https_absolute_uri_over_socks5_returns_501_and_schemes_share_listener() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let a = resolve_cli_proxy(&format!("socks5://u:p@{addr}"))
            .await
            .unwrap();
        let b = resolve_cli_proxy(&format!("socks5h://u:p@{addr}"))
            .await
            .unwrap();
        assert_eq!(a, b);

        let parsed = ProxyUrl::parse(&a).unwrap();
        let auth_hdr = format!("Basic {}", STANDARD.encode(parsed.auth.as_deref().unwrap()));
        let mut client = TcpStream::connect(("127.0.0.1", parsed.port))
            .await
            .unwrap();
        let req = format!(
            "GET https://203.107.1.1/183012/ss HTTP/1.1\r\nHost: 203.107.1.1\r\nProxy-Authorization: {auth_hdr}\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp = [0u8; 128];
        let n = client.read(&mut resp).await.unwrap();
        assert!(
            String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 501"),
            "{}",
            String::from_utf8_lossy(&resp[..n])
        );
    }
}
