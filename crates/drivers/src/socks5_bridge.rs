//! Loopback HTTP egress gateway for CLIs and HTTP clients that either do not natively speak
//! `socks5://` (e.g. Claude, Codex, Cursor, CodeBuddy, Qoder) or use an authenticated `http://`
//! upstream whose real credentials must stay inside memory rather than leaking into child
//! process environments, `Bash` subshells, logs, or `runtime-host` spec files.
//!
//! Each distinct upstream proxy gets one lazily spawned `127.0.0.1:<port>` listener protected by
//! a per-bridge random HTTP Basic auth credential (`http://ca:<token>@127.0.0.1:<port>`), with
//! LRU eviction when the bridge table grows large.

mod tunnel;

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
use tunnel::{
    MAX_HEADER_BYTES, UPSTREAM_TIMEOUT, connect_http_tunnel, connect_http_upstream,
    find_header_end, has_https_scheme, is_basic_auth_match, parse_host_port,
    parse_http_forward_target,
};

const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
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
            if seen_keys.contains(&key.as_str()) {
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
        let inherited = effective_proxy_url(&[]).filter(|u| needs_gateway(u)).or_else(|| {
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
                match connect_socks_upstream(host, *port, auth.as_deref(), &dst_host, dst_port).await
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
            let Ok(mut up) = connect_http_upstream(host.as_str(), *port).await else {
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

#[cfg(test)]
mod tests;
