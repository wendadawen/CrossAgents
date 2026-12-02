//! Account management: accounts, live status, token usage and login.

mod crud;
mod egress;
mod judge;
mod login;
mod models;
mod risk;
mod status;
mod usage;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, Agent, AgentId, CoreError, EgressPolicy, Event,
    EventBus, EventKind, RateLimits, Store,
};
use tokio::sync::Mutex;

pub(crate) use judge::{Fit, Health};
#[cfg(test)]
pub(crate) use judge::expiring_of;

use login::LoginProcess;
use models::ModelReads;

/// The `originator` Claude Code and Codex record for a session CrossAgents started.
pub(super) const ORIGIN_CROSSAGENTS: &str = "crossagents";
pub(super) const LOGIN_URL_WAIT: Duration = Duration::from_secs(20);
/// How long a login served as a local page may take to start answering.
pub(super) const SERVE_READY_WAIT: Duration = Duration::from_secs(30);
/// How often the account is read while its login page is up.
pub(super) const SERVE_LOGIN_POLL: Duration = Duration::from_secs(3);
/// When a login nobody finishes is stopped, page or not.
pub(super) const LOGIN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// A status older than this is refreshed in the background while it is still served.
pub(super) const STATUS_TTL: Duration = Duration::from_secs(60);
/// Upper bound a bulk `/v1/quota` overview will wait for a cold provider probe before
/// returning a background-loading placeholder so slow CLIs never stall the hub or GUI.
pub(super) const OVERVIEW_PROBE_WAIT: Duration = Duration::from_secs(8);
/// How long choosing an agent's account waits for an account that has not been read yet.
pub(super) const PREFERRED_READ_WAIT: Duration = Duration::from_secs(5);

/// The last status read per account, with when.
pub(super) type Statuses = Arc<std::sync::Mutex<HashMap<String, (Instant, AccountStatus)>>>;

/// The per-account risk record ([`crossagents_core::Health`]), shared with background reads.
pub(super) type RiskRecords = std::sync::Mutex<HashMap<String, crossagents_core::Health>>;

/// `[accounts]` egress overrides from `config.toml`, resolved against each account's own
/// choice and its provider default.
#[derive(Clone, Default)]
pub(super) struct EgressSettings {
    default: Option<EgressPolicy>,
    by_provider: BTreeMap<String, EgressPolicy>,
    by_account: BTreeMap<String, EgressPolicy>,
}

#[derive(Clone)]
pub(super) struct Observation {
    pub(super) at: DateTime<Utc>,
    pub(super) limits: RateLimits,
    pub(super) top_group: Option<String>,
    pub(super) refusal: Option<String>,
}

#[derive(Default)]
pub(super) struct FingerprintSettings {
    pub(super) echo_url: Option<String>,
    pub(super) history_days: u32,
    pub(super) block_country_change: bool,
}

/// Coordinates `EventKind::PluginChanged` notifications emitted by background model
/// discovery so `Accounts::on_event` does not wipe the cache that discovery just populated.
#[derive(Default)]
pub(super) struct DiscoveryEventState {
    gate: Mutex<()>,
    ignored_plugin_changed_seqs: std::sync::Mutex<HashSet<u64>>,
}

/// Stops a live agent session when an account pauses on a risk signal.
/// Implemented by [`crate::runtime::Runtime`] and registered via [`Accounts::set_stopper`]
/// so `accounts` stays decoupled from `runtime`.
#[async_trait::async_trait]
pub(crate) trait AgentStopper: Send + Sync {
    async fn stop_agent(&self, id: AgentId) -> Result<(), CoreError>;
}

pub(crate) struct Accounts {
    pub(in crate::accounts) bus: Arc<EventBus>,
    pub(in crate::accounts) providers: BTreeMap<String, Arc<dyn AccountProvider>>,
    /// Where new accounts' homes go: `<crossagents home>/accounts`.
    pub(in crate::accounts) root: PathBuf,
    /// Running login processes by account id.
    pub(in crate::accounts) logins: Arc<Mutex<HashMap<String, LoginProcess>>>,
    /// The quota agents last reported per account, with when.
    pub(in crate::accounts) observed: std::sync::Mutex<HashMap<String, Observation>>,
    /// Status reads, served at once: a provider read can take seconds (it may start the
    /// vendor's CLI), so only an account's first one is waited for.
    pub(in crate::accounts) statuses: Statuses,
    pub(in crate::accounts) status_notify: Arc<tokio::sync::Notify>,
    /// Owned by this hub instance, keyed by the full account configuration. A ticket
    /// prevents a pre-login or pre-install response from repopulating invalidated data.
    pub(in crate::accounts) model_reads: Arc<std::sync::Mutex<ModelReads>>,
    /// Accounts whose status is being read in the background.
    pub(in crate::accounts) refreshing: Arc<std::sync::Mutex<HashSet<String>>>,
    pub(in crate::accounts) refresh_attempts: std::sync::Mutex<HashMap<String, Instant>>,
    /// Resolved defaults, populated by provider probes, never by a blocking health read.
    pub(in crate::accounts) default_models: Arc<std::sync::Mutex<HashMap<String, String>>>,
    /// Serialize directory claims so concurrent site accounts cannot share a profile.
    pub(in crate::accounts) creating: Mutex<()>,
    /// `[accounts]` egress overrides; empty unless the hub is given them.
    pub(in crate::accounts) egress: std::sync::RwLock<EgressSettings>,
    /// Unified network defaults, cached exit probes, and anti-CN direct protection.
    pub(in crate::accounts) network: Arc<crate::network::NetworkService>,
    pub(in crate::accounts) fingerprint_settings: FingerprintSettings,
    pub(in crate::accounts) fingerprint_lock: Mutex<()>,
    pub(in crate::accounts) fingerprint_proxy: Arc<std::sync::Mutex<HashMap<String, bool>>>,
    /// Per-account risk record (`crossagents_core::Health`): counting and the pause live in
    /// [`crossagents_orchestrator::risk`]. An `Arc` so a background status read can record a
    /// login that fell away without holding `Accounts`. A paused account is excluded from
    /// routing and only a person re-arms it.
    pub(in crate::accounts) risk: Arc<RiskRecords>,
    /// Accounts a session may not start on until a person confirms the exit country change:
    /// why, for the GUI. Set where the country change is refused, cleared when it is approved
    /// or when a later exit passes without one.
    pub(in crate::accounts) egress_blocks: std::sync::Mutex<HashMap<String, String>>,
    pub(in crate::accounts) discovery_events: Arc<DiscoveryEventState>,
    pub(in crate::accounts) stopper: Arc<OnceLock<Weak<dyn AgentStopper>>>,
}

impl Accounts {
    pub(crate) fn with_fingerprint(
        mut self,
        echo_url: Option<String>,
        history_days: u32,
        block_country_change: bool,
    ) -> Self {
        self.fingerprint_settings = FingerprintSettings {
            echo_url,
            history_days,
            block_country_change,
        };
        self
    }

    pub(crate) fn echo_url(&self) -> Option<&str> {
        self.fingerprint_settings.echo_url.as_deref()
    }

    pub(crate) fn new(
        bus: Arc<EventBus>,
        providers: Vec<Arc<dyn AccountProvider>>,
        root: PathBuf,
    ) -> Self {
        Self {
            bus,
            providers: providers
                .into_iter()
                .map(|p| (p.name().to_owned(), p))
                .collect(),
            root,
            logins: Arc::default(),
            observed: std::sync::Mutex::default(),
            statuses: Arc::default(),
            status_notify: Arc::default(),
            model_reads: Arc::default(),
            refreshing: Arc::default(),
            refresh_attempts: std::sync::Mutex::default(),
            default_models: Arc::default(),
            creating: Mutex::new(()),
            egress: std::sync::RwLock::default(),
            network: Arc::new(crate::network::NetworkService::in_memory()),
            fingerprint_settings: FingerprintSettings {
                block_country_change: true,
                ..Default::default()
            },
            fingerprint_lock: Mutex::new(()),
            fingerprint_proxy: Arc::default(),
            risk: Arc::default(),
            egress_blocks: std::sync::Mutex::default(),
            discovery_events: Arc::default(),
            stopper: Arc::default(),
        }
    }

    pub(crate) fn set_stopper(&self, stopper: Weak<dyn AgentStopper>) {
        let _ = self.stopper.set(stopper);
    }

    /// Attaches the hub's [`crate::network::NetworkService`] so account probes, sessions, and
    /// real-IP CN-direct protection share one unified network policy.
    pub(crate) fn with_network(mut self, network: Arc<crate::network::NetworkService>) -> Self {
        self.network = network;
        self
    }

    pub(crate) async fn invalidate_for_network_change(&self) {
        self.statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.model_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate_all();
        if let Ok(accounts) = self.store().list_accounts().await {
            for raw in accounts {
                if let Ok(provider) = self.provider(&raw.provider) {
                    let effective = self.with_effective_proxy(&raw);
                    provider.forget_status(&effective);
                }
            }
        }
    }

    pub(crate) fn effective_proxy_for(&self, account: &Account) -> Option<String> {
        self.network.effective_proxy_choice(account.proxy.as_deref())
    }

    /// Fails for an account set to `proxy_only` when it has no usable proxy: an explicit
    /// `proxy` (an agent's override, else the account's own) must be a proxy URL, and with
    /// none named the system or environment proxy must exist. Every path that would reach
    /// the vendor calls this first, so none of them falls back to this machine's address.
    pub(super) fn ensure_usable_proxy(
        &self,
        account: &Account,
        proxy: Option<&str>,
    ) -> Result<(), CoreError> {
        let resolved = proxy
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| self.effective_proxy_for(account));
        let usable = proxy_usable(
            resolved.as_deref(),
            crossagents_drivers::process::effective_proxy_url(&[]).is_some(),
        );
        match proxy_only_refusal(account, usable) {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    pub(crate) fn cached_status(&self, id: &str) -> Option<AccountStatus> {
        self.statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .map(|(_, status)| status.clone())
    }

    pub(super) fn with_effective_proxy(&self, account: &Account) -> Account {
        let mut out = account.clone();
        out.proxy = self.effective_proxy_for(account);
        out
    }

    pub(crate) fn store(&self) -> &Arc<dyn Store> {
        self.bus.store()
    }

    pub(crate) fn provider_names(&self) -> Vec<String> {
        self.providers.keys().cloned().collect()
    }

    /// Whether `plugin` runs on accounts the hub manages (Claude, Codex); others need none.
    pub(crate) fn manages(&self, plugin: &str) -> bool {
        self.providers.contains_key(plugin)
    }

    pub(crate) fn provider(&self, name: &str) -> Result<&Arc<dyn AccountProvider>, CoreError> {
        self.providers.get(name).ok_or_else(|| {
            CoreError::Conflict(format!(
                "no account support for {name:?} (available: {})",
                self.provider_names().join(", ")
            ))
        })
    }

    /// Reads every account's status in the background, so the first page to ask does not
    /// wait for the vendors' CLIs.
    pub(crate) fn warm(self: &Arc<Self>) {
        let accounts = self.clone();
        tokio::spawn(async move {
            let Ok(list) = accounts.store().list_accounts().await else {
                return;
            };
            for account in list {
                if let Ok(provider) = accounts.provider(&account.provider) {
                    accounts.refresh_status(account, provider.clone());
                }
            }
        });
    }

    /// Follows agents' quota reports and announces changes per account.
    pub(crate) fn watch(self: &Arc<Self>) {
        let mut events = self.bus.subscribe();
        let accounts = self.clone();
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                accounts.on_event(&event).await;
            }
        });
    }

    /// Publishes `EventKind::PluginChanged` for a user visibility toggle (`models.json`)
    /// without triggering `Accounts::on_event` to mark cached models stale or forget CLI
    /// status.
    pub(crate) async fn publish_plugin_visibility_changed(&self, name: &str) -> Result<(), CoreError> {
        let _gate = self.discovery_events.gate.lock().await;
        let event = self
            .bus
            .publish(EventKind::PluginChanged {
                name: name.to_owned(),
            })
            .await?;
        record_ignored_plugin_changed_seq(&self.discovery_events, event.seq);
        Ok(())
    }

    pub(super) async fn on_event(&self, event: &Event) {
        match &event.kind {
            EventKind::AccountLoginFinished { id, ok: true, .. } => {
                self.invalidate_model_reads(id);
            }
            EventKind::AccountRemoved { id } => {
                self.clear_model_reads(id);
            }
            EventKind::AgentRateLimits { id, limits } => {
                if let Some(account) = self.observe(*id, limits).await {
                    let _ = self
                        .bus
                        .publish(EventKind::AccountQuotaUpdated { id: account })
                        .await;
                }
            }
            EventKind::PluginChanged { name } => {
                {
                    let _gate = self.discovery_events.gate.lock().await;
                    if self
                        .discovery_events
                        .ignored_plugin_changed_seqs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&event.seq)
                    {
                        return;
                    }
                }
                let Ok(provider) = self.provider(name).cloned() else {
                    return;
                };
                let Ok(accounts) = self.store().list_accounts().await else {
                    return;
                };
                for account in accounts.into_iter().filter(|a| a.provider == *name) {
                    self.invalidate_model_reads(&account.id);
                    provider.forget_status(&self.with_effective_proxy(&account));
                    self.refresh_status(account, provider.clone());
                }
            }
            _ => {}
        }
    }
}

fn record_ignored_plugin_changed_seq(discovery: &DiscoveryEventState, seq: u64) {
    let mut seqs = discovery
        .ignored_plugin_changed_seqs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seqs.len() >= 256 {
        let cutoff = seq.saturating_sub(256);
        seqs.retain(|&s| s >= cutoff);
    }
    seqs.insert(seq);
}

pub(super) async fn publish_discovery_plugin_changed(
    bus: &EventBus,
    discovery: &DiscoveryEventState,
    provider: &str,
) {
    let _gate = discovery.gate.lock().await;
    if let Ok(event) = bus
        .publish(EventKind::PluginChanged {
            name: provider.to_owned(),
        })
        .await
    {
        record_ignored_plugin_changed_seq(discovery, event.seq);
    }
}

pub(super) fn migrate_map_key<V>(map: &mut HashMap<String, V>, old_id: &str, new_id: &str) {
    if let Some(value) = map.remove(old_id) {
        map.insert(new_id.to_owned(), value);
    }
}

/// `codex` -> `Codex`, `codebuddy` -> `CodeBuddy`.
pub(super) fn capitalize(word: &str) -> String {
    if word == "codebuddy" {
        return "CodeBuddy".into();
    }
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

pub(crate) fn account_of(agent: &Agent) -> Option<String> {
    agent
        .config
        .get("account")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// Whether the traffic has a proxy to go through: an explicit proxy URL, or, when no explicit
/// choice is named (`proxy` is `None`), the system or environment proxy. `"direct"` and an
/// invalid value are not usable.
pub(super) fn proxy_usable(proxy: Option<&str>, system_proxy: bool) -> bool {
    crossagents_drivers::process::is_explicit_proxy_url(proxy) || (proxy.is_none() && system_proxy)
}

/// The refusal for an account that is set to `proxy_only` (its own `egress`, not the default)
/// and has no usable proxy. `None` for every other account, whatever its proxy: `None`
/// egress and `allow_direct` keep their old behaviour.
pub(super) fn proxy_only_refusal(account: &Account, usable: bool) -> Option<CoreError> {
    if usable || account.egress != Some(EgressPolicy::ProxyOnly) {
        return None;
    }
    let name = if account.label.trim().is_empty() {
        account.id.as_str()
    } else {
        account.label.as_str()
    };
    Some(CoreError::Conflict(format!(
        "账号 {name} 设为只走代理，但没有可用的代理；请在服务页给它配代理，或把出口策略改成允许直连"
    )))
}

pub(super) fn apply_proxy_pairs(env: &mut Vec<(String, String)>, proxy: &str) {
    let pairs = crossagents_drivers::process::explicit_proxy_env(Some(proxy));
    if pairs.is_empty() {
        return;
    }
    env.retain(|(k, _)| {
        !crossagents_drivers::process::is_proxy_env_key(k) && !k.eq_ignore_ascii_case("NO_PROXY")
    });
    env.extend(pairs);
}
