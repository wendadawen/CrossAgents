use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub(super) const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const MAX_HEADER_BYTES: usize = 16 * 1024;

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

pub(super) async fn connect_http_tunnel(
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

pub(super) fn is_basic_auth_match(header_val: &str, expected_b64: &str) -> bool {
    let trimmed = header_val.trim();
    let Some((scheme, token)) = trimmed.split_once(char::is_whitespace) else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Basic") && token.trim() == expected_b64
}

pub(super) async fn connect_http_upstream(host: &str, port: u16) -> Result<TcpStream, ()> {
    tokio::time::timeout(UPSTREAM_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| ())
        .and_then(|r| r.map_err(|_| ()))
}

pub(super) fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

pub(super) fn has_https_scheme(target: &str) -> bool {
    target
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
}

fn strip_http_scheme(target: &str) -> Option<&str> {
    let prefix = target.get(..7)?;
    prefix.eq_ignore_ascii_case("http://").then(|| &target[7..])
}

pub(super) fn parse_http_forward_target(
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

pub(super) fn parse_host_port(raw: &str, default_port: u16) -> Option<(String, u16)> {
    let authority = raw.trim();
    if authority.is_empty() || authority.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let authority = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
                None if after.is_empty() => default_port,
                None => return None,
            };
            (host.to_owned(), port)
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => {
                let parsed = port.parse::<u16>().ok().filter(|p| *p > 0)?;
                (host.to_owned(), parsed)
            }
            Some(_) => return None,
            None => (authority.to_owned(), default_port),
        },
    };
    if host.is_empty()
        || port == 0
        || host
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b < 0x20 || b == 0x7f)
    {
        return None;
    }
    Some((host, port))
}
