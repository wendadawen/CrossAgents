//! Proxy connectivity checks, SOCKS5 CONNECT, TLS reachability, and egress echo probes.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_core::{CoreError, EgressPolicy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::env::{ProxyUrl, effective_proxy, no_proxy_env};

/// How long a proxy gets to accept a connection before it counts as down.
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the proxy gets to carry a TLS handshake to the vendor's API.
///
/// Generous on purpose: a working node took 6.6s for one API host on this machine. The
/// check only separates "the tunnel carries bytes" from "it carries none", so waiting is
/// cheaper than calling a working proxy dead.
const REACH_TIMEOUT: Duration = Duration::from_secs(10);

/// How much of the proxy's `CONNECT` answer is read before giving up on it.
const CONNECT_ANSWER_LIMIT: usize = 8 * 1024;

/// Fails when the proxy a vendor CLI would be pointed at cannot carry the CLI's traffic.
///
/// A CLI started against a dead proxy runs fine and then cannot reach its API: the turn
/// stalls, or fails much later with something that never mentions the proxy. A connection
/// test at launch is the check that is unambiguous — a refused port is a dead proxy,
/// whatever the CLI would have made of it.
///
/// An open port is not enough on its own: a proxy can accept `CONNECT`, answer `200
/// Connection established`, and still carry nothing because its route to that one host is
/// dead. The CLI then fails minutes into a turn with a TLS error that names no proxy (seen:
/// a rule that sent the vendor's API through a node that could not reach it). `reach` is
/// the host the CLI has to get to, which [`reach_through`] checks with a real handshake;
/// `None` when the caller cannot name it, and only the port is checked.
///
/// `env` is what the caller adds to the CLI's environment after [`system_proxy_env`]: if it
/// names a proxy, that is the one the CLI ends up using.
///
/// `policy` decides what happens when the proxy is up but its route to `reach` is dead:
///
/// * [`EgressPolicy::ProxyOnly`] fails with an error that names the host and the policy to
///   change. No direct connection is attempted, so the vendor never sees this machine's
///   own address instead of the proxy node, and nothing is added to [`DIRECT_HOSTS`] — the
///   fast path that would send a later launch straight out does not apply either. The
///   account's login is what the proxy is there to protect; a session that cannot use the
///   proxy is a session that does not run.
/// * [`EgressPolicy::AllowDirect`] keeps the old behaviour byte for byte: a host that
///   answers directly is exempted from the proxy for this launch, the returned variables
///   go into the CLI's environment last, and that host is remembered in [`DIRECT_HOSTS`]
///   for [`DIRECT_TTL`] so later launches skip the wait. This is the right choice for a
///   vendor or gateway that is reachable without the proxy anyway, where a direct
///   connection exposes nothing extra.
pub async fn check_proxy(
    env: &[(String, String)],
    reach: Option<&str>,
    policy: EgressPolicy,
) -> Result<Vec<(String, String)>, CoreError> {
    let Some(proxy) = require_proxy(effective_proxy(env), policy)? else {
        return Ok(Vec::new());
    };
    probe(&proxy).await?;
    let Some(host) = reach.filter(|h| {
        !is_loopback_host(h)
            && matches!(
                proxy.scheme.as_str(),
                "http" | "socks5" | "socks5h" | "socks"
            )
    }) else {
        return Ok(Vec::new());
    };
    if policy == EgressPolicy::AllowDirect && goes_direct(host) {
        return Ok(bypass_env(env, host));
    }
    let Err(err) = reach_through(&proxy, host).await else {
        return Ok(Vec::new());
    };
    if policy == EgressPolicy::ProxyOnly {
        return Err(CoreError::Agent(format!(
            "to protect this account, refusing to reach {host} over a bare-IP direct \
             connection: the proxy {} is up but cannot carry the traffic ({err}) — fix the \
             proxy node, or set the account's egress policy to allow_direct",
            proxy.redacted_url()
        )));
    }
    if reach_directly(host).await {
        DIRECT_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_owned(), std::time::Instant::now());
        return Ok(bypass_env(env, host));
    }
    Err(err)
}

pub(super) fn require_proxy(
    proxy: Option<ProxyUrl>,
    policy: EgressPolicy,
) -> Result<Option<ProxyUrl>, CoreError> {
    if proxy.is_none() && policy == EgressPolicy::ProxyOnly {
        return Err(CoreError::Agent(
            "to protect this account, refusing a bare-IP direct connection: no proxy is configured — configure HTTPS_PROXY or a system proxy, or set [accounts.egress_by_account] for this account to allow_direct".to_owned(),
        ));
    }
    Ok(proxy)
}
/// Hosts the proxy could not reach but a direct connection could, with when that was
/// found: later launches go direct at once instead of waiting out [`REACH_TIMEOUT`] again.
pub(super) static DIRECT_HOSTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

/// How long a host found reachable only directly keeps skipping the proxy check: the proxy
/// may be fixed (a rule added, a node switched) in the meantime.
const DIRECT_TTL: Duration = Duration::from_secs(10 * 60);

pub(super) fn goes_direct(host: &str) -> bool {
    DIRECT_HOSTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(host)
        .is_some_and(|found| found.elapsed() < DIRECT_TTL)
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost")
        || trimmed.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `NO_PROXY` for a CLI that has to reach `host` directly: what it would have had anyway
/// (the caller's own value first, else the hub's merged with loopback), plus the host's
/// domain, so its sibling hosts (`api.` next to `www.`) go direct as well.
pub(super) fn bypass_env(overrides: &[(String, String)], host: &str) -> Vec<(String, String)> {
    let domain = host.strip_prefix("www.").unwrap_or(host);
    let own = overrides
        .iter()
        .rev()
        .find(|(key, value)| key.eq_ignore_ascii_case("NO_PROXY") && !value.is_empty())
        .map(|(_, value)| value.clone());
    let base = own.unwrap_or_else(|| {
        no_proxy_env()
            .into_iter()
            .next()
            .expect("no_proxy_env names one variable")
            .1
    });
    let updated = if base.split(',').any(|entry| entry.trim() == domain) {
        base
    } else {
        format!("{base},{domain}")
    };
    vec![
        ("NO_PROXY".to_owned(), updated.clone()),
        ("no_proxy".to_owned(), updated),
    ]
}

/// Whether `host` answers a TLS hello on port 443 without any proxy.
async fn reach_directly(host: &str) -> bool {
    let Ok(Ok(mut stream)) =
        tokio::time::timeout(PROXY_CONNECT_TIMEOUT, TcpStream::connect((host, 443))).await
    else {
        return false;
    };
    if stream.write_all(&client_hello(host)).await.is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    matches!(
        tokio::time::timeout(REACH_TIMEOUT, stream.read(&mut byte)).await,
        Ok(Ok(n)) if n > 0
    )
}
fn percent_decode(raw: &str) -> Vec<u8> {
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub(crate) fn proxy_auth_header(auth: Option<&str>) -> String {
    let Some(creds) = auth.filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let decoded = match creds.split_once(':') {
        Some((user, pass)) => {
            let mut buf = percent_decode(user);
            buf.push(b':');
            buf.extend_from_slice(&percent_decode(pass));
            buf
        }
        None => percent_decode(creds),
    };
    let encoded = STANDARD.encode(&decoded);
    format!("Proxy-Authorization: Basic {encoded}\r\n")
}

/// Performs a SOCKS5 greeting (supporting no-auth and RFC 1929 username/password auth)
/// and opens a `CONNECT` tunnel to `target_host:target_port`.
pub(crate) async fn socks5_connect(
    stream: &mut TcpStream,
    auth: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<(), String> {
    let creds = match auth.filter(|s| !s.is_empty()) {
        Some(raw) => {
            let (user, pass) = raw.split_once(':').unwrap_or((raw, ""));
            let user = percent_decode(user);
            let pass = percent_decode(pass);
            if user.len() > 255 || pass.len() > 255 {
                return Err("SOCKS5 username/password exceeds 255 bytes".to_owned());
            }
            Some((user, pass))
        }
        None => None,
    };
    if creds.is_some() {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| e.to_string())?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|e| e.to_string())?;
    if reply[0] != 0x05 {
        return Err(format!("unexpected SOCKS version {}", reply[0]));
    }
    match reply[1] {
        0x00 => {}
        0x02 => {
            let Some((user, pass)) = creds else {
                return Err("SOCKS5 proxy requested username/password authentication".to_owned());
            };
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len() as u8);
            auth_req.extend_from_slice(&user);
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(&pass);
            stream
                .write_all(&auth_req)
                .await
                .map_err(|e| e.to_string())?;
            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|e| e.to_string())?;
            if auth_reply[1] != 0x00 {
                return Err("SOCKS5 proxy authentication failed".to_owned());
            }
        }
        other => return Err(format!("SOCKS5 proxy refused auth method 0x{other:02x}")),
    }
    let req = match target_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(v4)) => {
            let mut buf = Vec::with_capacity(10);
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x01]);
            buf.extend_from_slice(&v4.octets());
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            let mut buf = Vec::with_capacity(22);
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x04]);
            buf.extend_from_slice(&v6.octets());
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
        Err(_) => {
            let host_bytes = target_host.as_bytes();
            if host_bytes.len() > 255 {
                return Err("target hostname exceeds 255 bytes".to_owned());
            }
            let mut buf = Vec::with_capacity(7 + host_bytes.len());
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
            buf.extend_from_slice(host_bytes);
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
    };
    stream.write_all(&req).await.map_err(|e| e.to_string())?;
    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| e.to_string())?;
    if head[1] != 0x00 {
        return Err(format!("SOCKS5 CONNECT failed with status 0x{:02x}", head[1]));
    }
    let skip = match head[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| e.to_string())?;
            usize::from(len[0]) + 2
        }
        _ => return Err(format!("SOCKS5 invalid address type 0x{:02x}", head[3])),
    };
    let mut addr_buf = vec![0u8; skip];
    stream
        .read_exact(&mut addr_buf)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

const ECHO_TIMEOUT: Duration = Duration::from_secs(6);

fn parse_http_echo_authority(authority: &str) -> Option<(&str, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
            None if after.is_empty() => 80u16,
            None => return None,
        };
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => (!h.is_empty()).then_some((h, p.parse::<u16>().ok().filter(|p| *p > 0)?)),
        None => (!authority.is_empty()).then_some((authority, 80u16)),
    }
}

/// Read an explicitly configured `http://` echo URL through the selected HTTP or SOCKS5 proxy.
/// Refuses `"direct"`, unsupported schemes, timeouts and malformed replies (returns `None`).
pub async fn proxy_echo(url: &str, proxy_url: &str) -> Option<String> {
    let trimmed = proxy_url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("direct") {
        return None;
    }
    candidate_echo(url, Some(trimmed)).await
}

/// Reads an `http://` URL either directly (`proxy_url == None` or `"direct"`) or through an
/// HTTP / SOCKS5 proxy, for egress candidate discovery and fingerprinting.
pub async fn candidate_echo(url: &str, proxy_url: Option<&str>) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') || url.contains(['\r', '\n', '#']) {
        return None;
    }
    let (target_host, target_port) = parse_http_echo_authority(authority)?;
    match proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        None => direct_echo(target_host, target_port, authority, path).await,
        Some(raw) if raw.eq_ignore_ascii_case("direct") => {
            direct_echo(target_host, target_port, authority, path).await
        }
        Some(raw) => {
            let proxy = ProxyUrl::parse(raw)?;
            if proxy.scheme == "http" {
                let auth_header = proxy_auth_header(proxy.auth.as_deref());
                return tokio::time::timeout(ECHO_TIMEOUT, async {
                    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                        .await
                        .ok()?;
                    let request = format!(
                        "GET {url} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\n{auth_header}Connection: close\r\n\r\n"
                    );
                    stream.write_all(request.as_bytes()).await.ok()?;
                    read_http_body(&mut stream).await
                })
                .await
                .ok()
                .flatten();
            }
            if matches!(proxy.scheme.as_str(), "socks5" | "socks5h" | "socks") {
                return tokio::time::timeout(ECHO_TIMEOUT, async {
                    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                        .await
                        .ok()?;
                    socks5_connect(&mut stream, proxy.auth.as_deref(), target_host, target_port)
                        .await
                        .ok()?;
                    let request = format!(
                        "GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(request.as_bytes()).await.ok()?;
                    read_http_body(&mut stream).await
                })
                .await
                .ok()
                .flatten();
            }
            None
        }
    }
}

async fn direct_echo(
    target_host: &str,
    target_port: u16,
    authority: &str,
    path: &str,
) -> Option<String> {
    tokio::time::timeout(ECHO_TIMEOUT, async {
        let mut stream = TcpStream::connect((target_host, target_port)).await.ok()?;
        let request = format!(
            "GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.ok()?;
        read_http_body(&mut stream).await
    })
    .await
    .ok()
    .flatten()
}

async fn read_http_body(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > 16384 {
            return None;
        }
    }
    let response = String::from_utf8(bytes).ok()?;
    let (headers, body) = response.split_once("\r\n\r\n")?;
    if !headers.lines().next()?.contains(" 200 ")
        || headers.to_ascii_lowercase().contains("transfer-encoding:")
    {
        return None;
    }
    Some(body.to_owned())
}

pub(super) async fn probe(proxy: &ProxyUrl) -> Result<(), CoreError> {
    let target = (proxy.host.as_str(), proxy.port);
    let redacted = proxy.redacted_url();
    let failed = |detail: String| {
        CoreError::Agent(format!(
            "the proxy {redacted} is not usable ({detail}); start it, or set HTTPS_PROXY (or the system \
             proxy) to a working one"
        ))
    };
    match tokio::time::timeout(PROXY_CONNECT_TIMEOUT, TcpStream::connect(target)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(failed(err.to_string())),
        Err(_) => Err(failed(format!(
            "no connection within {}s",
            PROXY_CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// Fails when the proxy cannot carry a TLS handshake to `host`.
///
/// `CONNECT` is answered before the proxy has its upstream: a `200` only means the request
/// was understood, not that anything is behind it. The first byte the far end sends is the
/// first proof the tunnel reaches it, so a `ClientHello` goes in and a byte has to come
/// back.
pub(super) async fn reach_through(proxy: &ProxyUrl, host: &str) -> Result<(), CoreError> {
    let redacted = proxy.redacted_url();
    let failed = |detail: String| {
        CoreError::Agent(format!(
            "the proxy {redacted} is up but cannot reach {host} ({detail}); its route to that host \
             looks dead — give the proxy a direct rule for it, switch its node, or set \
             HTTPS_PROXY to a working proxy"
        ))
    };
    let mut stream = match tokio::time::timeout(
        PROXY_CONNECT_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => return Err(failed(err.to_string())),
        Err(_) => {
            return Err(failed(format!(
                "no connection within {}s",
                PROXY_CONNECT_TIMEOUT.as_secs()
            )));
        }
    };
    if matches!(proxy.scheme.as_str(), "socks5" | "socks5h" | "socks") {
        if let Err(err) =
            tokio::time::timeout(REACH_TIMEOUT, socks5_connect(&mut stream, proxy.auth.as_deref(), host, 443))
                .await
                .unwrap_or_else(|_| {
                    Err(format!(
                        "SOCKS5 handshake timed out after {}s",
                        REACH_TIMEOUT.as_secs()
                    ))
                })
        {
            return Err(failed(err));
        }
    } else {
        let auth_header = proxy_auth_header(proxy.auth.as_deref());
        let connect = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n{auth_header}\r\n");
        if let Err(err) = stream.write_all(connect.as_bytes()).await {
            return Err(failed(err.to_string()));
        }
        let answer =
            match tokio::time::timeout(PROXY_CONNECT_TIMEOUT, read_answer(&mut stream)).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(err)) => return Err(failed(err.to_string())),
                Err(_) => {
                    return Err(failed(format!(
                        "no answer to CONNECT within {}s",
                        PROXY_CONNECT_TIMEOUT.as_secs()
                    )));
                }
            };
        let status = answer.lines().next().unwrap_or_default();
        if !status.contains(" 200") {
            return Err(failed(format!("CONNECT was answered `{status}`")));
        }
    }
    if let Err(err) = stream.write_all(&client_hello(host)).await {
        return Err(failed(err.to_string()));
    }
    let mut byte = [0u8; 1];
    match tokio::time::timeout(REACH_TIMEOUT, stream.read(&mut byte)).await {
        Ok(Ok(0)) => Err(failed("the tunnel closed without a byte of TLS".to_owned())),
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(failed(err.to_string())),
        Err(_) => Err(failed(format!(
            "no TLS answer within {}s",
            REACH_TIMEOUT.as_secs()
        ))),
    }
}

/// The proxy's `CONNECT` answer, up to and including its blank line: a header left in the
/// socket would be read back as if the far end had sent it.
async fn read_answer(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while answer.len() < CONNECT_ANSWER_LIMIT {
        if stream.read(&mut byte).await? == 0 {
            break;
        }
        answer.push(byte[0]);
        if answer.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

/// A minimal TLS 1.2 `ClientHello` for `host`.
///
/// Nothing is verified and nothing is derived from it: the only question is whether the far
/// end answers at all, and any server answers a well-formed hello with a `ServerHello` or an
/// alert. Written out by hand to keep a TLS stack out of the dependency tree of a health
/// check — a server that got this far is reachable, which is all [`reach_through`] reports.
pub(super) fn client_hello(host: &str) -> Vec<u8> {
    let name = host.as_bytes();
    let mut server_name = Vec::new();
    server_name.extend_from_slice(&((name.len() + 3) as u16).to_be_bytes());
    server_name.push(0); // host_name
    server_name.extend_from_slice(&(name.len() as u16).to_be_bytes());
    server_name.extend_from_slice(name);

    let mut extensions = Vec::new();
    extensions.extend_from_slice(&[0x00, 0x00]); // server_name
    extensions.extend_from_slice(&(server_name.len() as u16).to_be_bytes());
    extensions.extend_from_slice(&server_name);

    let suites: [u16; 6] = [0xc02b, 0xc02f, 0x009c, 0x009d, 0x002f, 0x0035];
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2
    body.extend_from_slice(&[0x5a; 32]); // random: fixed, nothing is derived from it
    body.push(0); // no session id
    body.extend_from_slice(&((suites.len() * 2) as u16).to_be_bytes());
    for suite in suites {
        body.extend_from_slice(&suite.to_be_bytes());
    }
    body.extend_from_slice(&[0x01, 0x00]); // one compression method: none
    body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
    body.extend_from_slice(&extensions);

    let mut handshake = vec![0x01];
    handshake.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]); // 3-byte length
    handshake.extend_from_slice(&body);

    let mut record = vec![0x16, 0x03, 0x01]; // handshake, TLS 1.0 record version
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}
