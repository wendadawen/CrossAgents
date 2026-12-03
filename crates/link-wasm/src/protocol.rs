//! Mobile/WASM `iroh` helpers and async framing built on the canonical wire protocol in
//! `crossagents_link::proto` (`ALPN = crossagents/link/1`).

pub use crossagents_link::PairedCredentials;
pub use crossagents_link::proto::{
    ALPN, CODE_PREFIX, DEFAULT_N0_RELAYS_NO_DOT, FALLBACK_WAVE_SIZE, Hello, Invite,
    InviteCodecError, LineFrameError, MAX_LINE, QUIC_HANDSHAKE_TIMEOUT, QUIC_KEEP_ALIVE,
    QUIC_MAX_IDLE_TIMEOUT, Reply, TUNNEL_READ_BUF, decode_json_line, encode_json_line,
    encode_pipelined_tunnel,
};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{EndpointAddr, EndpointId, RelayUrl};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use url::Url;

/// What the app keeps after a redeem: the hub's `{ device, token }` plus how to reach it again.
#[derive(Debug, Clone, Serialize)]
pub struct PairedRecord {
    #[serde(flatten)]
    pub credentials: PairedCredentials,
    pub host: String,
    pub endpoint: String,
    pub relay: String,
    pub custom_relay: bool,
    pub addrs: Vec<String>,
}

impl PairedRecord {
    pub fn new(credentials: PairedCredentials, invite: &Invite, relay: String) -> Self {
        Self {
            credentials,
            host: invite.host.clone(),
            endpoint: invite.endpoint.clone(),
            relay,
            custom_relay: invite.custom_relay,
            addrs: invite.addrs.clone(),
        }
    }
}

pub fn decode_invite(code: &str) -> Result<Invite, String> {
    let invite = Invite::decode_payload(code).map_err(|err| match err {
        InviteCodecError::MissingPrefix => {
            format!("不是有效的 CrossAgents 配对码（应以 {CODE_PREFIX} 开头）")
        }
        InviteCodecError::BadBase64(e) => format!("配对码内容损坏（base64url）：{e}"),
        InviteCodecError::BadJson(e) => format!("配对码格式损坏：{e}"),
    })?;
    invite
        .endpoint
        .parse::<EndpointId>()
        .map_err(|e| format!("配对码中不包含有效的 Hub 公钥：{e}"))?;
    Ok(invite)
}

pub fn parsed_invite_target(invite: &Invite) -> Result<(EndpointId, Option<RelayUrl>, bool), String> {
    parse_target(
        &invite.endpoint,
        invite.relay.as_deref(),
        invite.custom_relay,
    )
}

pub fn sanitized_relay_string(invite: &Invite) -> Option<String> {
    invite
        .relay
        .as_deref()
        .and_then(|r| sanitize_relay_url(r).ok())
        .map(|u| u.to_string())
}

#[derive(Debug, Clone, Deserialize)]
pub struct TunnelConfig {
    pub endpoint: String,
    #[serde(default)]
    pub relay: Option<String>,
    #[serde(default)]
    pub custom_relay: bool,
    pub token: String,
    #[serde(default)]
    pub os: Option<String>,
}

impl TunnelConfig {
    pub fn parsed_target(&self) -> Result<(EndpointId, Option<RelayUrl>, bool), String> {
        parse_target(&self.endpoint, self.relay.as_deref(), self.custom_relay)
    }
}

/// Parses a relay URL and removes any trailing dot from its domain name so iOS Safari / WebKit
/// `fetch()` and `new WebSocket()` never trip over absolute FQDN trailing dots.
pub fn sanitize_relay_url(raw: &str) -> Result<RelayUrl, String> {
    let trimmed = raw.trim();
    let mut parsed = Url::parse(trimmed).map_err(|e| format!("无效的中继地址 {trimmed}：{e}"))?;
    if let Some(host) = parsed.host_str() {
        let clean_host = host.trim_end_matches('.');
        if !clean_host.is_empty() && clean_host.len() != host.len() {
            let owned = clean_host.to_owned();
            parsed
                .set_host(Some(&owned))
                .map_err(|e| format!("无法规范化中继域名 {trimmed}：{e}"))?;
        }
    }
    Ok(RelayUrl::from(parsed))
}

pub fn parse_target(
    endpoint: &str,
    relay: Option<&str>,
    custom_relay: bool,
) -> Result<(EndpointId, Option<RelayUrl>, bool), String> {
    let id = endpoint
        .trim()
        .parse::<EndpointId>()
        .map_err(|e| format!("无效的 Hub 公钥：{e}"))?;
    let relay_url = match relay.map(str::trim).filter(|r| !r.is_empty()) {
        Some(raw) => Some(sanitize_relay_url(raw)?),
        None => None,
    };
    Ok((id, relay_url, custom_relay))
}

pub fn endpoint_addr_for(id: EndpointId, relay: &RelayUrl) -> EndpointAddr {
    EndpointAddr::new(id).with_relay_url(relay.clone())
}

/// Builds the ordered list of relays to try in the browser or mobile client:
/// - Custom relay: ONLY the hub's custom relay.
/// - Public n0 relay: the hub's advertised relay first (sanitized), followed by the remaining
///   n0 relays without trailing dots in case the hub switched home relays after pairing.
pub fn candidate_relays(
    preferred: Option<RelayUrl>,
    custom_relay: bool,
) -> Result<Vec<RelayUrl>, String> {
    if custom_relay {
        let relay = preferred.ok_or_else(|| {
            "Hub 配置了自建中继，但配对信息里缺少中继地址，请重新扫码配对".to_owned()
        })?;
        return Ok(vec![relay]);
    }
    let mut list = Vec::with_capacity(DEFAULT_N0_RELAYS_NO_DOT.len() + 1);
    if let Some(pref) = preferred {
        list.push(pref);
    }
    for raw in DEFAULT_N0_RELAYS_NO_DOT {
        if let Ok(url) = sanitize_relay_url(raw)
            && !list.contains(&url)
        {
            list.push(url);
        }
    }
    Ok(list)
}

pub async fn write_hello_line<W: AsyncWrite + Unpin>(
    send: &mut W,
    value: &Hello,
) -> Result<(), String> {
    let bytes = encode_json_line(value).map_err(|e| format!("序列化握手消息失败：{e}"))?;
    send.write_all(&bytes)
        .await
        .map_err(|e| format!("发送握手消息失败：{e}"))?;
    let _ = send.flush().await;
    Ok(())
}

pub async fn read_reply_line<R: AsyncBufRead + Unpin>(recv: &mut R) -> Result<Reply, String> {
    let mut line = Vec::new();
    recv.take(MAX_LINE as u64)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| format!("读取 Hub 握手应答失败：{e}"))?;
    decode_json_line(&line).map_err(|err| match err {
        LineFrameError::TooLong => "Hub 握手应答超过长度限制".into(),
        LineFrameError::ClosedBeforeNewline => "Hub 在完成握手前关闭了连接".into(),
        LineFrameError::InvalidUtf8(e) => format!("Hub 返回了无效的 UTF-8 应答：{e}"),
        LineFrameError::InvalidJson(e) => format!("Hub 返回了无效的 JSON 应答：{e}"),
    })
}

pub struct TunnelHandshakeError {
    pub code: String,
    pub message: String,
}

/// Opens a multiplexed QUIC bi-stream and pipelines `Hello::Tunnel\n` + the HTTP/1.1 request in a
/// single flight, cutting one full WAN relay RTT off every call.
pub async fn open_pipelined_tunnel(
    conn: &Connection,
    token: &str,
    http_req: &[u8],
) -> Result<(SendStream, BufReader<RecvStream>), TunnelHandshakeError> {
    let (mut send, recv) = conn.open_bi().await.map_err(|e| TunnelHandshakeError {
        code: "disconnected".into(),
        message: format!("隧道连接已断开：{e}"),
    })?;
    let payload = encode_pipelined_tunnel(token, http_req).map_err(|e| TunnelHandshakeError {
        code: "disconnected".into(),
        message: format!("序列化握手消息失败：{e}"),
    })?;
    send.write_all(&payload)
        .await
        .map_err(|e| TunnelHandshakeError {
            code: "disconnected".into(),
            message: format!("发送隧道请求失败：{e}"),
        })?;
    let _ = send.flush().await;

    let mut recv = BufReader::with_capacity(TUNNEL_READ_BUF, recv);
    let reply = read_reply_line(&mut recv)
        .await
        .map_err(|message| TunnelHandshakeError {
            code: "disconnected".into(),
            message,
        })?;
    if !reply.ok {
        return Err(TunnelHandshakeError {
            code: reply.code.unwrap_or_else(|| "error".into()),
            message: reply.error.unwrap_or_else(|| "Hub 拒绝了隧道请求".into()),
        });
    }
    Ok((send, recv))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_trailing_dot_and_preserves_prefix() {
        let a = sanitize_relay_url("https://usw1-1.relay.n0.iroh.link./").unwrap();
        assert_eq!(a.as_str(), "https://usw1-1.relay.n0.iroh.link/");

        let b = sanitize_relay_url("https://relay.example.com./custom").unwrap();
        assert_eq!(b.as_str(), "https://relay.example.com/custom/");

        let c = sanitize_relay_url("https://aps1-1.relay.n0.iroh.link").unwrap();
        assert_eq!(c.as_str(), "https://aps1-1.relay.n0.iroh.link/");
    }

    #[test]
    fn decodes_valid_invite_and_orders_candidate_relays() {
        assert!(decode_invite("bad-code").is_err());
        let inv = Invite {
            endpoint: "6f1758b74080c9b676b8987e6aa84e4dff382096d2c2dd375c670d75e2d12d5a".into(),
            relay: Some("https://euc1-1.relay.n0.iroh.link./".into()),
            custom_relay: false,
            addrs: vec!["192.168.1.5:5555".into()],
            secret: "abc123".into(),
            host: "DESKTOP-TEST".into(),
            expires: 4_000_000_000,
        };
        let encoded = inv.encode();
        let decoded = decode_invite(&encoded).unwrap();
        assert_eq!(decoded, inv);
        let (id, relay, custom) = parsed_invite_target(&decoded).unwrap();
        assert_eq!(id.to_string(), inv.endpoint);
        assert!(!custom);
        assert_eq!(
            relay.as_ref().unwrap().as_str(),
            "https://euc1-1.relay.n0.iroh.link/"
        );

        let candidates = candidate_relays(relay, custom).unwrap();
        assert_eq!(candidates.len(), 4);
        assert_eq!(candidates[0].as_str(), "https://euc1-1.relay.n0.iroh.link/");
        assert!(candidates.iter().all(|u| !u.host_str().unwrap().ends_with('.')));

        let custom_only = candidate_relays(
            Some(sanitize_relay_url("https://my.relay.org./iroh").unwrap()),
            true,
        )
        .unwrap();
        assert_eq!(custom_only.len(), 1);
        assert_eq!(custom_only[0].as_str(), "https://my.relay.org/iroh/");
    }

    #[tokio::test]
    async fn async_hello_and_reply_line_round_trip() {
        let mut wire = Vec::new();
        write_hello_line(
            &mut wire,
            &Hello::Redeem {
                secret: "s1".into(),
                name: "Phone".into(),
                os: Some("android".into()),
            },
        )
        .await
        .unwrap();
        let parsed_hello: Hello = decode_json_line(&wire).unwrap();
        assert!(matches!(
            parsed_hello,
            Hello::Redeem { secret, name, os }
                if secret == "s1" && name == "Phone" && os.as_deref() == Some("android")
        ));

        let reply_bytes = encode_json_line(&Reply {
            ok: true,
            code: None,
            error: None,
            paired: None,
        })
        .unwrap();
        let mut reader = BufReader::new(reply_bytes.as_slice());
        let reply = read_reply_line(&mut reader).await.unwrap();
        assert!(reply.ok);
    }
}
