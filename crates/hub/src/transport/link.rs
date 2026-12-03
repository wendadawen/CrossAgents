//! The hub's built-in hole-punching entrance: an iroh
//! endpoint that carries a paired client's streams to the hub's loopback port, and the
//! one-time pairing codes that pair such a client.
//!
//! Off until the person turns it on (`<home>/link.json`); the endpoint's key is
//! `<home>/link.key`, so the hub keeps its id across restarts and codes made before a restart
//! still name it (the codes themselves live in memory and do not survive one).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use chrono::{DateTime, Duration, Utc};
use crossagents_api_types::{LinkInvite, LinkState, LinkStatus};
use crossagents_core::{DeviceLevel, DeviceOs};
use crossagents_link::{Gate, Invite, Network, PairedCredentials, PairedDevice, Refusal};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Narrow upward-free seam through which [`LinkService`]'s QUIC gate authenticates devices and
/// redeems pairing invites without `transport` importing `api`.
#[async_trait::async_trait]
pub(crate) trait LinkAccess: Send + Sync {
    async fn authenticate_device(&self, token: &str) -> Result<bool, String>;
    async fn take_invite(&self, secret: &str) -> Option<DeviceLevel>;
    async fn issue_device(
        &self,
        name: &str,
        level: DeviceLevel,
        os: Option<DeviceOs>,
    ) -> Result<crossagents_api_types::CreateDeviceResponse, String>;
}

/// How long a pairing code works.
pub(crate) const INVITE_TTL_MINUTES: i64 = 30;
/// Codes waiting at once; making another drops the oldest.
const MAX_INVITES: usize = 16;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Config {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay: Option<String>,
}

pub(crate) struct LinkService {
    home: PathBuf,
    network: Arc<crate::network::NetworkService>,
    op_lock: Mutex<()>,
    inner: Mutex<Inner>,
    /// sha256(secret) → (when it expires, granted device level).
    invites: Mutex<HashMap<String, (DateTime<Utc>, DeviceLevel)>>,
}

#[derive(Default)]
struct Inner {
    generation: u64,
    running: Option<Running>,
    error: Option<String>,
}

struct Running {
    endpoint: iroh::Endpoint,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    proxy: Option<String>,
}

impl LinkService {
    #[cfg(test)]
    pub(crate) fn new(home: &Path) -> Self {
        Self::with_network(home, Arc::new(crate::network::NetworkService::in_memory()))
    }

    pub(crate) fn with_network(home: &Path, network: Arc<crate::network::NetworkService>) -> Self {
        Self {
            home: home.to_path_buf(),
            network,
            op_lock: Mutex::default(),
            inner: Mutex::default(),
            invites: Mutex::default(),
        }
    }

    fn config_file(&self) -> PathBuf {
        self.home.join("link.json")
    }

    fn key_file(&self) -> PathBuf {
        self.home.join("link.key")
    }

    fn config(&self) -> Config {
        std::fs::read_to_string(self.config_file())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, config: &Config) -> anyhow::Result<()> {
        let file = self.config_file();
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::paths::write_atomic(&file, &serde_json::to_vec_pretty(config)?)?;
        Ok(())
    }

    /// At hub start: brings the entrance up when the person left it on.
    pub(crate) async fn resume<A: LinkAccess + 'static>(&self, access: &Arc<A>, hub: SocketAddr) {
        let _op = self.op_lock.lock().await;
        let config = self.config();
        if config.enabled {
            let _ = self.start(access, hub, &config).await;
        }
    }

    /// Turns the entrance on or off and keeps the choice.
    pub(crate) async fn set<A: LinkAccess + 'static>(
        &self,
        access: &Arc<A>,
        hub: SocketAddr,
        enabled: bool,
        relay: Option<String>,
    ) -> anyhow::Result<LinkStatus> {
        let gate: Arc<dyn Gate> = Arc::new(HubGate {
            access: Arc::downgrade(access) as Weak<dyn LinkAccess>,
        });
        self.set_with_gate(gate, hub, enabled, relay).await
    }

    async fn set_with_gate(
        &self,
        gate: Arc<dyn Gate>,
        hub: SocketAddr,
        enabled: bool,
        relay: Option<String>,
    ) -> anyhow::Result<LinkStatus> {
        let relay = relay.map(|r| r.trim().to_owned()).filter(|r| !r.is_empty());
        if let Some(url) = &relay {
            url.parse::<iroh::RelayUrl>()
                .map_err(|e| anyhow::anyhow!("中继地址无效（{url}）：{e}"))?;
        }
        let _op = self.op_lock.lock().await;
        let config = Config { enabled, relay };
        self.stop().await;
        if enabled {
            if self.start_with_gate(gate, hub, &config).await {
                self.save(&config)?;
            }
        } else {
            self.invites.lock().await.clear();
            self.save(&config)?;
        }
        Ok(self.status().await)
    }

    async fn start<A: LinkAccess + 'static>(
        &self,
        access: &Arc<A>,
        hub: SocketAddr,
        config: &Config,
    ) -> bool {
        let gate: Arc<dyn Gate> = Arc::new(HubGate {
            access: Arc::downgrade(access) as Weak<dyn LinkAccess>,
        });
        self.start_with_gate(gate, hub, config).await
    }

    async fn start_with_gate(&self, gate: Arc<dyn Gate>, hub: SocketAddr, config: &Config) -> bool {
        let my_gen = {
            let mut inner = self.inner.lock().await;
            inner.generation += 1;
            inner.error = None;
            inner.generation
        };
        let display_proxy = resolve_proxy(self.network.default_proxy().as_deref());
        let dial_proxy = match display_proxy.as_deref() {
            Some(raw) if raw.eq_ignore_ascii_case("direct") => Some("direct".to_owned()),
            Some(raw) => match crossagents_drivers::socks5_bridge::resolve_cli_proxy(raw).await {
                Ok(bridged) => Some(bridged),
                Err(err) => {
                    let msg = err.to_string();
                    tracing::warn!(error = %msg, "link: cannot prepare proxy gateway");
                    let mut inner = self.inner.lock().await;
                    if inner.generation == my_gen {
                        inner.error = Some(msg);
                    }
                    return false;
                }
            },
            None => None,
        };
        let network = Network {
            proxy: dial_proxy,
            relay: config.relay.as_deref().and_then(|r| r.parse().ok()),
        };
        let endpoint = match crossagents_link::load_or_create_key(&self.key_file()) {
            Ok(key) => crossagents_link::bind(Some(key), true, &network).await,
            Err(err) => Err(err),
        };
        let endpoint = match endpoint {
            Ok(endpoint) => endpoint,
            Err(err) => {
                tracing::warn!(error = %err, "link: cannot start");
                let mut inner = self.inner.lock().await;
                if inner.generation == my_gen {
                    inner.error = Some(format!("{err:#}"));
                }
                return false;
            }
        };
        let mut inner = self.inner.lock().await;
        if inner.generation != my_gen {
            drop(inner);
            endpoint.close().await;
            return false;
        }
        tracing::info!(endpoint = %endpoint.id(), proxy = ?display_proxy.as_deref().map(redact), "link: entrance open");
        let cancel = CancellationToken::new();
        let task = tokio::spawn(crossagents_link::serve(
            endpoint.clone(),
            hub,
            gate,
            cancel.clone(),
        ));
        inner.running = Some(Running {
            endpoint,
            cancel,
            task,
            proxy: display_proxy,
        });
        true
    }

    /// Re-binds the P2P entrance when Hub's `default_proxy` changes so `iroh` picks up the
    /// updated HTTP/SOCKS5/`direct` route immediately.
    pub(crate) async fn reload_for_network<A: LinkAccess + 'static>(
        &self,
        access: &Arc<A>,
        hub: SocketAddr,
    ) {
        let _op = self.op_lock.lock().await;
        let config = self.config();
        if !config.enabled {
            return;
        }
        self.stop().await;
        let _ = self.start(access, hub, &config).await;
    }

    /// Closes the entrance (hub stopping, or turned off).
    pub(crate) async fn stop(&self) {
        let running = {
            let mut inner = self.inner.lock().await;
            inner.generation += 1;
            inner.error = None;
            inner.running.take()
        };
        if let Some(running) = running {
            running.cancel.cancel();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), running.task).await;
        }
    }

    pub(crate) async fn status(&self) -> LinkStatus {
        let config = self.config();
        let pending = {
            let mut invites = self.invites.lock().await;
            let now = Utc::now();
            invites.retain(|_, (expires, _)| *expires > now);
            invites.len() as u32
        };
        let inner = self.inner.lock().await;
        let mut status = LinkStatus {
            enabled: config.enabled,
            state: LinkState::Off,
            endpoint: None,
            relay: None,
            relay_connected: false,
            custom_relay: config.relay.clone(),
            proxy: None,
            error: inner.error.clone(),
            addrs: Vec::new(),
            pending_invites: pending,
        };
        if let Some(running) = &inner.running {
            status.endpoint = Some(running.endpoint.id().to_string());
            status.proxy = running.proxy.as_deref().map(redact);
            status.addrs = crossagents_link::direct_addrs(&running.endpoint);
            if let Some((url, connected)) = crossagents_link::relay_status(&running.endpoint) {
                status.relay = Some(url);
                status.relay_connected = connected;
            }
            status.state = if status.relay_connected {
                LinkState::Online
            } else {
                LinkState::Starting
            };
        } else if config.enabled || inner.error.is_some() {
            status.state = LinkState::Failed;
        }
        status
    }

    /// A new one-time pairing code. Refused while the entrance is not running.
    pub(crate) async fn invite(
        &self,
        host: String,
        level: DeviceLevel,
    ) -> anyhow::Result<LinkInvite> {
        let endpoint = {
            let inner = self.inner.lock().await;
            let Some(running) = &inner.running else {
                anyhow::bail!("内置打洞没有开启：先在 设置 →「连接」里打开它");
            };
            running.endpoint.clone()
        };
        // Right after it opens the endpoint has no relay yet: give it a moment, so the code
        // carries where to find the hub. Without one the LAN addresses still work.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), endpoint.online()).await;
        let relay = crossagents_link::relay_status(&endpoint).map(|(url, _)| url);
        let addrs = crossagents_link::direct_addrs(&endpoint);
        let endpoint = endpoint.id().to_string();
        let config = self.config();
        let custom = config.relay.is_some();
        // 122 random bits: it only has to outlast 30 minutes of guessing over the relay.
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let expires_at = Utc::now() + Duration::minutes(INVITE_TTL_MINUTES);
        {
            let mut invites = self.invites.lock().await;
            let now = Utc::now();
            invites.retain(|_, (expires, _)| *expires > now);
            while invites.len() >= MAX_INVITES {
                let oldest = invites
                    .iter()
                    .min_by_key(|(_, (expires, _))| *expires)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(key) => invites.remove(&key),
                    None => break,
                };
            }
            invites.insert(digest(&secret), (expires_at, level));
        }
        let code = Invite {
            endpoint,
            relay: if custom { config.relay.clone() } else { relay },
            custom_relay: custom,
            addrs,
            secret,
            host,
            expires: expires_at.timestamp(),
        }
        .encode();
        Ok(LinkInvite {
            code,
            expires_at,
            level: Some(level),
        })
    }

    /// Takes a pairing code's secret: returns its granted level once, while it has not expired.
    pub(crate) async fn take(&self, secret: &str) -> Option<DeviceLevel> {
        let mut invites = self.invites.lock().await;
        match invites.remove(&digest(secret)) {
            Some((expires, level)) if expires > Utc::now() => Some(level),
            _ => None,
        }
    }
}

fn digest(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

/// Resolves the proxy used to reach relay servers: explicit Hub default wins (`"direct"`
/// stays `"direct"` so `crossagents_link::bind` skips `proxy_from_env`), else falls back to
/// [`hub_proxy`].
pub(crate) fn resolve_proxy(default_proxy: Option<&str>) -> Option<String> {
    match default_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw.eq_ignore_ascii_case("direct") => Some("direct".to_owned()),
        Some(url) => Some(url.to_owned()),
        None => hub_proxy(),
    }
}

/// The proxy the hub reaches the relay through: its own environment's, else the system's
/// (the same one it hands the CLIs, `crossagents_drivers::process::system_proxy_env`).
pub(crate) fn hub_proxy() -> Option<String> {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(key)
            && !value.trim().is_empty()
        {
            return Some(value.trim().to_owned());
        }
    }
    crossagents_drivers::process::system_proxy_env()
        .into_iter()
        .find(|(k, _)| k == "HTTPS_PROXY")
        .map(|(_, v)| v)
}

/// `scheme://host:port` without a password.
fn redact(proxy: &str) -> String {
    match proxy.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
            format!("{scheme}://{}", host.trim_end_matches('/'))
        }
        None => proxy
            .rsplit_once('@')
            .map_or(proxy, |(_, host)| host)
            .to_owned(),
    }
}

struct HubGate {
    access: Weak<dyn LinkAccess>,
}

impl HubGate {
    fn access(&self) -> Result<Arc<dyn LinkAccess>, Refusal> {
        self.access
            .upgrade()
            .ok_or_else(|| Refusal::new("unavailable", "the hub is stopping"))
    }
}

#[async_trait::async_trait]
impl Gate for HubGate {
    async fn tunnel(&self, token: &str) -> Result<(), Refusal> {
        let access = self.access()?;
        match access.authenticate_device(token).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(Refusal::new(
                "unauthorized",
                "this device was revoked or its token is not valid",
            )),
            Err(err) => Err(Refusal::new("unavailable", err)),
        }
    }

    async fn redeem(
        &self,
        secret: &str,
        name: &str,
        os: Option<&str>,
    ) -> Result<PairedCredentials, Refusal> {
        let access = self.access()?;
        let Some(level) = access.take_invite(secret).await else {
            return Err(Refusal::new(
                "expired",
                "这个配对码已经用过、过期，或 Hub 重启过，请在 Hub 上重新生成一个",
            ));
        };
        let created = access
            .issue_device(name, level, os.and_then(DeviceOs::parse_reported))
            .await
            .map_err(|err| Refusal::new("bad_request", err))?;
        tracing::info!(device = %created.device.name, "link: device paired by code");
        let device = &created.device;
        Ok(PairedCredentials {
            device: PairedDevice {
                id: device.id.clone(),
                name: device.name.clone(),
                level: device.level.word().to_owned(),
                created_at: device
                    .created_at
                    .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
                os: device.os.map(|os| os.word().to_owned()),
            },
            token: created.token,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxies_lose_their_password() {
        assert_eq!(
            redact("http://u:p@127.0.0.1:7890/"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(redact("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(redact("u:p@h:1"), "h:1");
    }

    #[tokio::test]
    async fn codes_are_taken_once_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let link = LinkService::new(dir.path());
        assert!(
            link.invite("x".into(), DeviceLevel::Write).await.is_err(),
            "not running"
        );
        link.invites.lock().await.insert(
            digest("live"),
            (Utc::now() + Duration::minutes(1), DeviceLevel::Admin),
        );
        link.invites.lock().await.insert(
            digest("old"),
            (Utc::now() - Duration::minutes(1), DeviceLevel::Write),
        );
        assert_eq!(link.take("live").await, Some(DeviceLevel::Admin));
        assert_eq!(link.take("live").await, None, "a code works once");
        assert_eq!(
            link.take("old").await,
            None,
            "an expired code does not work"
        );
        assert_eq!(link.take("never").await, None);
        assert_eq!(link.status().await.state, LinkState::Off);
    }

    struct NoopGate;

    #[async_trait::async_trait]
    impl Gate for NoopGate {
        async fn tunnel(&self, _token: &str) -> Result<(), Refusal> {
            Ok(())
        }

        async fn redeem(
            &self,
            _secret: &str,
            _name: &str,
            _os: Option<&str>,
        ) -> Result<PairedCredentials, Refusal> {
            Err(Refusal::new("expired", "unused"))
        }
    }

    #[test]
    fn save_writes_atomically_without_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let link = LinkService::new(dir.path());
        let cfg = Config {
            enabled: true,
            relay: Some("https://relay.example.com/".into()),
        };
        link.save(&cfg).unwrap();
        assert_eq!(link.config(), cfg);
        assert!(!dir.path().join("link.json.partial").exists());
    }

    #[tokio::test]
    async fn failed_start_does_not_persist_enabled_link_config() {
        let dir = tempfile::tempdir().unwrap();
        let net_path = dir.path().join("network.json");
        std::fs::write(&net_path, r#"{"default_proxy":"not-a-valid-proxy"}"#).unwrap();
        let network = Arc::new(crate::network::NetworkService::load(net_path, false));
        let link = LinkService::with_network(dir.path(), network);

        let initial = Config {
            enabled: false,
            relay: Some("https://relay.example.com/".into()),
        };
        link.save(&initial).unwrap();

        let status = link
            .set_with_gate(
                Arc::new(NoopGate),
                "127.0.0.1:0".parse().unwrap(),
                true,
                None,
            )
            .await
            .unwrap();
        assert_eq!(status.state, LinkState::Failed);
        assert!(status.error.is_some());
        assert_eq!(link.config(), initial);
    }
}
