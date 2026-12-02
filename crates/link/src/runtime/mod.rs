//! Hole-punched iroh runtime: the hub's side ([`serve`]) and the client's local forward ([`forward`]).

mod client;
mod framing;
mod server;
#[cfg(test)]
mod tests;

use std::fmt;
use std::net::{IpAddr, SocketAddr};

use anyhow::{Result, anyhow};
use iroh::endpoint::{QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey, Watcher as _};
use serde::{Deserialize, Serialize};

use crate::proto::{
    ALPN, HELLO_TIMEOUT, Invite, PairedCredentials, QUIC_KEEP_ALIVE, QUIC_MAX_IDLE_TIMEOUT,
    Refusal,
};

pub use client::{forward, forward_until, redeem};
pub use server::{load_or_create_key, serve};

impl Invite {
    /// Reads a pasted code and validates its hub `EndpointId`. Whitespace (a code broken over
    /// lines) is ignored.
    pub fn decode(code: &str) -> Result<Self> {
        let invite = Self::decode_payload(code)?;
        invite
            .endpoint
            .parse::<EndpointId>()
            .map_err(|e| anyhow!("the pairing code names no valid hub: {e}"))?;
        Ok(invite)
    }

    /// Where to dial.
    pub fn target(&self) -> Result<Target> {
        let mut target = Target::new(&self.endpoint, self.relay.as_deref())?;
        target.custom_relay = self.custom_relay && target.relay.is_some();
        target.addrs = self.addrs.iter().filter_map(|a| a.parse().ok()).collect();
        Ok(target)
    }
}

/// A hub to dial: its id and, as a hint, its relay.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: EndpointId,
    pub relay: Option<RelayUrl>,
    /// `relay` is the hub's own relay: dial with it as this side's relay too.
    pub custom_relay: bool,
    /// Direct addresses to try besides the relay.
    pub addrs: Vec<SocketAddr>,
}

impl Target {
    pub fn new(endpoint: &str, relay: Option<&str>) -> Result<Self> {
        let id = endpoint
            .trim()
            .parse::<EndpointId>()
            .map_err(|e| anyhow!("invalid endpoint id {endpoint:?}: {e}"))?;
        let relay = match relay.map(str::trim).filter(|r| !r.is_empty()) {
            Some(url) => Some(
                url.parse::<RelayUrl>()
                    .map_err(|e| anyhow!("invalid relay url {url:?}: {e}"))?,
            ),
            None => None,
        };
        Ok(Self {
            id,
            relay,
            custom_relay: false,
            addrs: Vec::new(),
        })
    }

    /// How a client reaching this hub binds.
    pub fn network(&self, proxy: Option<String>) -> Network {
        Network {
            proxy,
            relay: self.relay.clone().filter(|_| self.custom_relay),
        }
    }

    fn addr(&self) -> EndpointAddr {
        let mut addr = EndpointAddr::new(self.id);
        if let Some(relay) = &self.relay {
            addr = addr.with_relay_url(relay.clone());
        }
        for ip in &self.addrs {
            addr = addr.with_ip_addr(*ip);
        }
        addr
    }
}

/// What the hub decides: which tokens may tunnel, and redeeming pairing codes.
#[async_trait::async_trait]
pub trait Gate: Send + Sync + 'static {
    async fn tunnel(&self, token: &str) -> Result<(), Refusal>;
    async fn redeem(
        &self,
        secret: &str,
        name: &str,
        os: Option<&str>,
    ) -> Result<PairedCredentials, Refusal>;
}

/// How an endpoint reaches the outside.
#[derive(Debug, Clone, Default)]
pub struct Network {
    /// An HTTP proxy for the relay (`http://127.0.0.1:7890`); none: `HTTPS_PROXY` and the
    /// like from the environment, when set.
    pub proxy: Option<String>,
    /// A self-hosted relay to use instead of n0's.
    pub relay: Option<RelayUrl>,
}

fn redact_proxy_in_err(proxy: &str) -> String {
    let trimmed = proxy.trim();
    if let Some((prefix, host)) = trimmed.rsplit_once('@') {
        let scheme_user = match prefix.split_once("://") {
            Some((scheme, creds)) => match creds.split_once(':') {
                Some((user, _)) => format!("{scheme}://{user}:***"),
                None => format!("{scheme}://***"),
            },
            None => "***".to_owned(),
        };
        return format!("{scheme_user}@{host}");
    }
    trimmed.to_owned()
}

/// An endpoint with n0's relays (or `network.relay`) and address lookup, through the proxy.
pub async fn bind(secret: Option<SecretKey>, accept: bool, network: &Network) -> Result<Endpoint> {
    let mut transport_builder = QuicTransportConfig::builder().keep_alive_interval(QUIC_KEEP_ALIVE);
    if let Ok(timeout) = QUIC_MAX_IDLE_TIMEOUT.try_into() {
        transport_builder = transport_builder.max_idle_timeout(Some(timeout));
    }
    let mut builder =
        Endpoint::builder(presets::N0).transport_config(transport_builder.build());
    builder = match network
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(raw) if raw.eq_ignore_ascii_case("direct") => builder,
        Some(proxy) => {
            let url = proxy
                .parse()
                .map_err(|e| anyhow!("invalid proxy {:?}: {e}", redact_proxy_in_err(proxy)))?;
            builder.proxy_url(url)
        }
        None => builder.proxy_from_env(),
    };
    if let Some(relay) = &network.relay {
        builder = builder.relay_mode(iroh::RelayMode::custom([relay.clone()]));
    }
    if let Some(secret) = secret {
        builder = builder.secret_key(secret);
    }
    if accept {
        builder = builder.alpns(vec![ALPN.to_vec()]);
    }
    builder
        .bind()
        .await
        .map_err(|e| anyhow!("cannot open the hole-punching endpoint: {e}"))
}

/// The endpoint's direct addresses (LAN and, once known, public ones), filtering out
/// loopback, link-local, multicast, ULA, and Clash/Mihomo Fake-IP virtual tunnel addresses.
pub fn direct_addrs(endpoint: &Endpoint) -> Vec<String> {
    endpoint
        .addr()
        .ip_addrs()
        .filter(|addr| is_usable_direct_ip(addr.ip()))
        .map(|a| a.to_string())
        .collect()
}

fn is_usable_direct_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
            {
                return false;
            }
            let octets = v4.octets();
            !(octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            let link_local = (first & 0xffc0) == 0xfe80;
            let ula = (first & 0xfe00) == 0xfc00;
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && !link_local
                && !ula
        }
    }
}

/// The hub's relay as it stands: its url and whether the endpoint is connected to it.
pub fn relay_status(endpoint: &Endpoint) -> Option<(String, bool)> {
    endpoint
        .home_relay_status()
        .get()
        .first()
        .map(|status| (status.url().to_string(), status.is_connected()))
}

/// What the client tells whoever started it, one JSON line each on stdout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The local port is open.
    Listening { port: u16 },
    /// A connection to the hub is up; `direct` once hole punching won, else through a relay.
    Connected { direct: bool },
    /// The path changed (a relayed connection went direct, or back).
    Path { direct: bool },
    /// Dialling the hub failed; the next local connection tries again.
    Unreachable { error: String },
    /// The hub refused the token: the device was revoked. The client exits after this.
    Unauthorized { error: String },
}

/// Why redeeming a pairing code failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// This side could not open an endpoint for the code (a bad proxy or relay).
    Setup(String),
    /// The hub could not be reached, or the stream to it broke.
    Unreachable(String),
    /// The hub did not answer within [`HELLO_TIMEOUT`].
    Timeout,
    /// The hub answered with something that is not a redeem reply.
    Protocol(String),
    /// The hub refused the code; carries its reason.
    Refused(String),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(why) | Self::Unreachable(why) | Self::Protocol(why) | Self::Refused(why) => {
                f.write_str(why)
            }
            Self::Timeout => write!(f, "the hub did not answer ({}s)", HELLO_TIMEOUT.as_secs()),
        }
    }
}

impl std::error::Error for LinkError {}
