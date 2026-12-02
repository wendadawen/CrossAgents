//! Pure wire protocol constants, invite codec, and JSON-line framing for `crossagents/link/1`.
//!
//! Zero async runtime or `iroh` dependencies so native hub, CLI, browser WASM, and Android
//! clients share a single canonical source of truth.

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The protocol on the wire. A new incompatible version gets a new ALPN.
pub const ALPN: &[u8] = b"crossagents/link/1";
/// What a pairing code starts with: `ca1-` and base64url of an [`Invite`].
pub const CODE_PREFIX: &str = "ca1-";
/// The longest JSON handshake line either side reads.
pub const MAX_LINE: usize = 16 * 1024;
/// How long a desktop/CLI dial may take before giving up.
pub const DIAL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the hub waits for the first line of a stream.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// Keep-alive pings keep NAT, relay WebSockets, and mobile paths warm while idle.
pub const QUIC_KEEP_ALIVE: Duration = Duration::from_secs(15);
/// Tolerate background/radio pauses without keeping dead mobile QUIC sockets around for 10 minutes.
pub const QUIC_MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Per-relay QUIC handshake timeout after the relay WebSocket comes online.
pub const QUIC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);
/// Receive buffer size for pipelined tunnel HTTP/SSE reads.
pub const TUNNEL_READ_BUF: usize = 64 * 1024;
/// Backup relays launched in wave 1 during mobile Happy-Eyeballs relay racing.
pub const FALLBACK_WAVE_SIZE: usize = 2;

/// Browser-safe n0 production relays WITHOUT trailing dots in the hostname.
///
/// Desktop `iroh` formats default relay hostnames as absolute FQDNs ending in `.`
/// (e.g. `usw1-1.relay.n0.iroh.link.`). Apple WebKit / iOS Safari can fail or stall
/// TLS SNI / WebSocket upgrades when a trailing dot is present, while the relay servers
/// accept the clean hostname identically and route strictly by `EndpointId`.
pub const DEFAULT_N0_RELAYS_NO_DOT: &[&str] = &[
    "https://usw1-1.relay.n0.iroh.link/",
    "https://euc1-1.relay.n0.iroh.link/",
    "https://aps1-1.relay.n0.iroh.link/",
    "https://use1-1.relay.n0.iroh.link/",
];

/// What a pairing code carries. It is a credential until it is redeemed or expires: whoever
/// has it can pair one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    /// The hub's endpoint id (its public key).
    #[serde(rename = "e")]
    pub endpoint: String,
    /// The hub's home relay when the code was made: a hint, the id is enough to dial.
    #[serde(rename = "r", default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// The hub uses its own relay (`relay`) instead of n0's: the client must use it too.
    #[serde(rename = "c", default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_relay: bool,
    /// The hub's direct addresses when the code was made (its LAN addresses among them): on
    /// the same network these connect without any relay.
    #[serde(rename = "a", default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
    /// The one-time secret.
    #[serde(rename = "s")]
    pub secret: String,
    /// The hub machine's host name, to name it on the client.
    #[serde(rename = "h", default)]
    pub host: String,
    /// When the code stops working (unix seconds).
    #[serde(rename = "x")]
    pub expires: i64,
}

/// Failure decoding the base64url + JSON envelope of a `ca1-...` pairing code.
#[derive(Debug)]
pub enum InviteCodecError {
    MissingPrefix,
    BadBase64(base64::DecodeError),
    BadJson(serde_json::Error),
}

impl fmt::Display for InviteCodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPrefix => {
                write!(f, "not a CrossAgents pairing code (it starts with {CODE_PREFIX})")
            }
            Self::BadBase64(err) => {
                write!(f, "the pairing code is damaged (not base64url): {err}")
            }
            Self::BadJson(err) => write!(f, "the pairing code is damaged: {err}"),
        }
    }
}

impl std::error::Error for InviteCodecError {}

impl Invite {
    pub fn encode(&self) -> String {
        // Construct the JSON object directly so encoding is infallible while preserving `Invite`'s
        // wire schema (`skip_serializing_if` on `r`, `c`, and `a`).
        let mut map = serde_json::Map::new();
        map.insert("e".into(), serde_json::Value::String(self.endpoint.clone()));
        if let Some(relay) = &self.relay {
            map.insert("r".into(), serde_json::Value::String(relay.clone()));
        }
        if self.custom_relay {
            map.insert("c".into(), serde_json::Value::Bool(true));
        }
        if !self.addrs.is_empty() {
            map.insert(
                "a".into(),
                serde_json::Value::Array(
                    self.addrs
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        map.insert("s".into(), serde_json::Value::String(self.secret.clone()));
        map.insert("h".into(), serde_json::Value::String(self.host.clone()));
        map.insert("x".into(), serde_json::Value::from(self.expires));
        let json = serde_json::Value::Object(map).to_string();
        format!("{CODE_PREFIX}{}", URL_SAFE_NO_PAD.encode(json.as_bytes()))
    }

    /// Decodes a pasted `ca1-...` code's payload (ignoring whitespace). Callers with `iroh`
    /// additionally validate `invite.endpoint` as an `EndpointId`.
    pub fn decode_payload(code: &str) -> Result<Self, InviteCodecError> {
        let cleaned: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let Some(body) = cleaned.strip_prefix(CODE_PREFIX) else {
            return Err(InviteCodecError::MissingPrefix);
        };
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(InviteCodecError::BadBase64)?;
        serde_json::from_slice(&bytes).map_err(InviteCodecError::BadJson)
    }
}

/// The first line of every stream, client to hub.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Hello {
    Tunnel {
        token: String,
    },
    Redeem {
        secret: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        os: Option<String>,
    },
}

/// The hub's answer to a [`Hello`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    /// A short machine word for a refusal: `unauthorized`, `expired`, `bad_request`, `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What a redeem gives: the device and its token, as `POST /v1/devices` answers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<PairedCredentials>,
}

/// The device a redeemed pairing code created, as the hub's `Device` serializes it
/// (`level` and `os` as lowercase words, `created_at` as RFC 3339).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub level: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
}

/// What redeeming a pairing code gives: the new device and the token it tunnels with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedCredentials {
    pub device: PairedDevice,
    pub token: String,
}

/// Why the hub refused a stream.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl Reply {
    /// The hub accepted the stream.
    pub fn accepted() -> Self {
        Self {
            ok: true,
            code: None,
            error: None,
            paired: None,
        }
    }

    /// The hub redeemed a pairing code.
    pub fn paired(paired: PairedCredentials) -> Self {
        Self {
            paired: Some(paired),
            ..Self::accepted()
        }
    }

    pub fn refusal(refusal: Refusal) -> Self {
        Self {
            ok: false,
            code: Some(refusal.code.into()),
            error: Some(refusal.message),
            paired: None,
        }
    }
}

/// Failure decoding a newline-delimited JSON handshake frame.
#[derive(Debug)]
pub enum LineFrameError {
    TooLong,
    ClosedBeforeNewline,
    InvalidUtf8(std::string::FromUtf8Error),
    InvalidJson(serde_json::Error),
}

impl fmt::Display for LineFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "first line too long"),
            Self::ClosedBeforeNewline => write!(f, "stream closed before the first line"),
            Self::InvalidUtf8(err) => write!(f, "first line is not UTF-8: {err}"),
            Self::InvalidJson(err) => write!(f, "invalid JSON line: {err}"),
        }
    }
}

impl std::error::Error for LineFrameError {}

/// Serializes `value` as a single `\n`-terminated JSON line.
pub fn encode_json_line<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(line)
}

/// Encodes `Hello::Tunnel { token }\n` followed immediately by `payload` for single-flight
/// pipelined HTTP/SSE requests over an iroh bi-stream.
pub fn encode_pipelined_tunnel(token: &str, payload: &[u8]) -> Result<Vec<u8>, serde_json::Error> {
    let mut buf = encode_json_line(&Hello::Tunnel {
        token: token.to_owned(),
    })?;
    buf.extend_from_slice(payload);
    Ok(buf)
}

/// Validates a bounded `read_until(b'\n')` buffer and returns it as UTF-8.
pub fn decode_line_utf8(bytes: Vec<u8>) -> Result<String, LineFrameError> {
    if bytes.last() != Some(&b'\n') {
        return Err(if bytes.len() >= MAX_LINE {
            LineFrameError::TooLong
        } else {
            LineFrameError::ClosedBeforeNewline
        });
    }
    String::from_utf8(bytes).map_err(LineFrameError::InvalidUtf8)
}

/// Validates a bounded `read_until(b'\n')` buffer and deserializes its JSON payload.
pub fn decode_json_line<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, LineFrameError> {
    if bytes.last() != Some(&b'\n') {
        return Err(if bytes.len() >= MAX_LINE {
            LineFrameError::TooLong
        } else {
            LineFrameError::ClosedBeforeNewline
        });
    }
    serde_json::from_slice(bytes).map_err(LineFrameError::InvalidJson)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_payload_round_trips_and_tolerates_whitespace() {
        let inv = Invite {
            endpoint: "6f1758b74080c9b676b8987e6aa84e4dff382096d2c2dd375c670d75e2d12d5a".into(),
            relay: Some("https://euc1-1.relay.n0.iroh.link/".into()),
            custom_relay: true,
            addrs: vec!["192.168.1.5:4433".into()],
            secret: "tok".into(),
            host: "MAC".into(),
            expires: 4_000_000_000,
        };
        let encoded = inv.encode();
        assert!(encoded.starts_with(CODE_PREFIX));
        let wrapped = format!("  {}\n{}  ", &encoded[..16], &encoded[16..]);
        assert_eq!(Invite::decode_payload(&wrapped).unwrap(), inv);
        assert!(matches!(
            Invite::decode_payload("nope"),
            Err(InviteCodecError::MissingPrefix)
        ));
        let minimal = Invite {
            endpoint: "ep1".into(),
            relay: None,
            custom_relay: false,
            addrs: Vec::new(),
            secret: "sec".into(),
            host: String::new(),
            expires: 123,
        };
        assert_eq!(Invite::decode_payload(&minimal.encode()).unwrap(), minimal);
    }

    #[test]
    fn pipelined_tunnel_and_line_framing_round_trip() {
        let frame = encode_pipelined_tunnel("cad_abc", b"GET /v1/info HTTP/1.1\r\n\r\n").unwrap();
        let split = frame.iter().position(|&b| b == b'\n').unwrap() + 1;
        let hello: Hello = decode_json_line(&frame[..split]).unwrap();
        assert!(matches!(hello, Hello::Tunnel { token } if token == "cad_abc"));
        assert_eq!(&frame[split..], b"GET /v1/info HTTP/1.1\r\n\r\n");
        assert!(matches!(
            decode_json_line::<Reply>(b"{\"ok\":true}"),
            Err(LineFrameError::ClosedBeforeNewline)
        ));
        assert!(matches!(
            decode_json_line::<Reply>(&vec![b'x'; MAX_LINE]),
            Err(LineFrameError::TooLong)
        ));
    }

    #[test]
    fn paired_credentials_keep_the_hub_wire_format() {
        let wire = r#"{"ok":true,"paired":{"device":{"id":"d1","name":"laptop","level":"write","created_at":"2026-01-02T03:04:05Z","os":"macos","last_seen_at":"2026-01-02T03:04:06Z"},"token":"cad_x"}}"#;
        let reply: Reply = serde_json::from_str(wire).unwrap();
        let paired = reply.paired.as_ref().unwrap();
        assert_eq!(paired.device.level, "write");
        assert_eq!(paired.device.os.as_deref(), Some("macos"));
        assert_eq!(paired.token, "cad_x");
        let again = serde_json::to_value(&reply).unwrap();
        assert_eq!(again["paired"]["device"]["id"], "d1");
        assert!(again["paired"]["device"].get("last_seen_at").is_none());
        let no_os = PairedDevice {
            id: "d2".into(),
            name: "n".into(),
            level: "read".into(),
            created_at: "2026-01-02T03:04:05Z".into(),
            os: None,
        };
        assert!(serde_json::to_value(&no_os).unwrap().get("os").is_none());
    }
}
