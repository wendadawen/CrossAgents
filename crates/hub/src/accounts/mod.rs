//! Account management (docs/tasks/M5.md): accounts, live status, token usage and login.

mod egress;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crossagents_core::process::{NoWindow, Tree, spawn_tree};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use crossagents_api_types::{
    AccountUsageGroup, AccountUsageResponse, AccountUsageRow, CreateAccountApi,
    CreateAccountRequest, LoginStarted, UpdateAccountApi, UpdateAccountRequest, UsageSeriesGroup,
    UsageSeriesResponse,
};
use crossagents_core::{
    Account, AccountApi, AccountProvider, AccountStatus, Agent, AgentId, AgentKey, AgentStatus, CoreError,
    DataSource, EGRESS_ENV, EgressPolicy, Event, EventBus, EventKind, MACHINE_LOGIN_LABEL, RateLimits, Role, RunId,
    Store, TokenTotals, validate_slug,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{Mutex, mpsc};

/// The `originator` Claude Code and Codex record for a session CrossAgents started.
pub(crate) const ORIGIN_CROSSAGENTS: &str = "crossagents";
const LOGIN_URL_WAIT: Duration = Duration::from_secs(20);
/// How long a login served as a local page may take to start answering.
const SERVE_READY_WAIT: Duration = Duration::from_secs(30);
/// How often the account is read while its login page is up.
const SERVE_LOGIN_POLL: Duration = Duration::from_secs(3);
/// When a login nobody finishes is stopped, page or not.
const LOGIN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// A status older than this is refreshed in the background while it is still served.
const STATUS_TTL: Duration = Duration::from_secs(60);
/// Upper bound a bulk `/v1/quota` overview will wait for a cold provider probe before
/// returning a background-loading placeholder so slow CLIs never stall the hub or GUI.
const OVERVIEW_PROBE_WAIT: Duration = Duration::from_secs(8);
/// How long choosing an agent's account waits for an account that has not been read yet.
const PREFERRED_READ_WAIT: Duration = Duration::from_secs(5);

/// The last status read per account, with when.
type Statuses = Arc<std::sync::Mutex<HashMap<String, (Instant, AccountStatus)>>>;

#[derive(Default)]
struct ModelReads {
    next: u64,
    entries: HashMap<String, ModelRead>,
}

struct ModelRead {
    identity: String,
    ticket: u64,
    at: Instant,
    loading: bool,
    models: Vec<String>,
    efforts: std::collections::BTreeMap<String, Vec<String>>,
    speeds: std::collections::BTreeMap<String, Vec<crossagents_core::ModelSpeed>>,
}

fn model_identity(account: &Account) -> String {
    serde_json::to_string(account).unwrap()
}

/// The per-account risk record ([`crossagents_core::Health`]), shared with background reads.
type RiskRecords = std::sync::Mutex<HashMap<String, crossagents_core::Health>>;

/// `[accounts]` egress overrides from `config.toml`, resolved against each account's own
/// choice and its provider default (docs/ACCOUNT-RISK.md).
#[derive(Clone, Default)]
struct EgressSettings {
    default: Option<EgressPolicy>,
    by_provider: BTreeMap<String, EgressPolicy>,
    by_account: BTreeMap<String, EgressPolicy>,
}

#[derive(Clone)]
struct Observation {
    at: DateTime<Utc>,
    limits: RateLimits,
    top_group: Option<String>,
    refusal: Option<String>,
}

/// A running login tool with everything it started. On Windows a tool found as a `.cmd`
/// runs under `cmd.exe`, so killing the child alone would leave the real tool (`node`)
/// running; the [`Tree`] ends them all, and does when the hub exits too.
struct LoginProcess {
    child: tokio::process::Child,
    tree: Tree,
}

impl LoginProcess {
    fn kill(&mut self) {
        self.tree.end();
        let _ = self.child.start_kill();
    }
}

pub struct Accounts {
    bus: Arc<EventBus>,
    providers: BTreeMap<String, Arc<dyn AccountProvider>>,
    /// Where new accounts' homes go: `<crossagents home>/accounts`.
    root: PathBuf,
    /// Running login processes by account id.
    logins: Arc<Mutex<HashMap<String, LoginProcess>>>,
    /// The quota agents last reported per account, with when.
    observed: std::sync::Mutex<HashMap<String, Observation>>,
    /// Status reads, served at once: a provider read can take seconds (it may start the
    /// vendor's CLI), so only an account's first one is waited for.
    statuses: Statuses,
    /// Owned by this hub instance, keyed by the full account configuration. A ticket
    /// prevents a pre-login or pre-install response from repopulating invalidated data.
    model_reads: Arc<std::sync::Mutex<ModelReads>>,
    /// Accounts whose status is being read in the background.
    refreshing: Arc<std::sync::Mutex<HashSet<String>>>,
    refresh_attempts: std::sync::Mutex<HashMap<String, Instant>>,
    /// Resolved defaults, populated by provider probes, never by a blocking health read.
    default_models: Arc<std::sync::Mutex<HashMap<String, String>>>,
    /// Serialize directory claims so concurrent site accounts cannot share a profile.
    creating: Mutex<()>,
    /// `[accounts]` egress overrides; empty unless the hub is given them.
    egress: std::sync::RwLock<EgressSettings>,
    /// Unified network defaults, cached exit probes, and anti-CN direct protection.
    network: Arc<crate::network::NetworkService>,
    fingerprint_settings: FingerprintSettings,
    fingerprint_lock: Mutex<()>,
    fingerprint_proxy: Arc<std::sync::Mutex<HashMap<String, bool>>>,
    /// Per-account risk record (`crossagents_core::Health`): counting and the pause live in
    /// [`crossagents_orchestrator::risk`]. An `Arc` so a background status read can record a
    /// login that fell away without holding `Accounts`. A paused account is excluded from
    /// routing and only a person re-arms it (docs/ACCOUNT-RISK.md 「风控熔断」).
    risk: Arc<RiskRecords>,
    /// Accounts a session may not start on until a person confirms the exit country change:
    /// why, for the GUI. Set where the country change is refused, cleared when it is approved
    /// or when a later exit passes without one (docs/ACCOUNT-RISK.md「出口指纹」).
    egress_blocks: std::sync::Mutex<HashMap<String, String>>,
}

#[derive(Default)]
struct FingerprintSettings {
    echo_url: Option<String>,
    history_days: u32,
    block_country_change: bool,
}

impl Accounts {
    pub fn with_fingerprint(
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

    pub fn echo_url(&self) -> Option<&str> {
        self.fingerprint_settings.echo_url.as_deref()
    }

    pub fn new(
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
        }
    }

    /// Attaches the hub's [`crate::network::NetworkService`] so account probes, sessions, and
    /// real-IP CN-direct protection share one unified network policy.
    pub fn with_network(mut self, network: Arc<crate::network::NetworkService>) -> Self {
        self.network = network;
        self
    }

    pub fn network(&self) -> &Arc<crate::network::NetworkService> {
        &self.network
    }

    pub async fn invalidate_for_network_change(&self) {
        self.statuses.lock().unwrap().clear();
        self.model_reads.lock().unwrap().entries.clear();
        if let Ok(accounts) = self.store().list_accounts().await {
            for raw in accounts {
                if let Ok(provider) = self.provider(&raw.provider) {
                    let effective = self.with_effective_proxy(&raw);
                    provider.forget_status(&effective);
                }
            }
        }
    }

    pub fn effective_proxy_for(&self, account: &Account) -> Option<String> {
        self.network.effective_proxy_choice(account.proxy.as_deref())
    }

    /// Fails for an account set to `proxy_only` when it has no usable proxy: an explicit
    /// `proxy` (an agent's override, else the account's own) must be a proxy URL, and with
    /// none named the system or environment proxy must exist. Every path that would reach
    /// the vendor calls this first, so none of them falls back to this machine's address.
    fn ensure_usable_proxy(&self, account: &Account, proxy: Option<&str>) -> Result<(), CoreError> {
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

    pub fn cached_status(&self, id: &str) -> Option<AccountStatus> {
        self.statuses
            .lock()
            .unwrap()
            .get(id)
            .map(|(_, status)| status.clone())
    }

    fn with_effective_proxy(&self, account: &Account) -> Account {
        let mut out = account.clone();
        out.proxy = self.effective_proxy_for(account);
        out
    }

    /// Brings the stored accounts in line with what CrossAgents owns, at startup:
    ///
    /// - A vendor that only has the machine's own login (Antigravity, Cursor, CodeBuddy: see
    ///   [`AccountProvider::multi_account`]) has exactly one account, that login. Any other
    ///   account of such a vendor stored by an older version is forgotten here: it is no
    ///   longer listed or probed, and its agents run on the machine login. Its files are left
    ///   where they are.
    /// - An account of Claude, Codex or Qoder that sits on the CLI's own directory
    ///   (`~/.codex`, `~/.claude`, Qoder's default home) is moved to a fresh
    ///   `<data>/accounts/<id>/`. It keeps its id and label and now reads as not logged in.
    ///   The conversations of the agents that ran on it are carried along
    ///   ([`Self::carry_sessions`]), or `--resume <id>` would find nothing in the new home.
    ///
    /// The person's own directory is never written, and read only for those session files.
    pub async fn migrate_stored(&self) -> Result<(), CoreError> {
        let _creating = self.creating.lock().await;
        let agents = self.store().list_agents().await?;
        for account in self.store().list_accounts().await? {
            let Some(provider) = self.providers.get(&account.provider) else {
                continue;
            };
            if !provider.multi_account() {
                let Some(login) = provider.default_home() else {
                    continue;
                };
                if same_path(&login, &account.home) {
                    continue;
                }
                self.store().delete_account(&account.id).await?;
                self.forget_account_state(&account.id);
                self.bus
                    .publish(EventKind::AccountRemoved {
                        id: account.id.clone(),
                    })
                    .await?;
                tracing::info!(account = %account.id, provider = %account.provider, "forgot an extra account of a vendor that only has the machine login");
                continue;
            }
            if !provider
                .user_homes()
                .iter()
                .any(|own| same_path(own, &account.home))
            {
                continue;
            }
            let home = self.fresh_home(&account.id);
            std::fs::create_dir_all(&home).map_err(|e| {
                CoreError::Storage(format!("cannot create {}: {e}", home.display()))
            })?;
            let moved = Account {
                home,
                ..account.clone()
            };
            let carried = carry_sessions(provider.as_ref(), &account, &moved.home, &agents, self.store().as_ref()).await;
            self.store().update_account(&moved).await?;
            self.forget_account_state(&moved.id);
            provider.forget_status(&account);
            self.bus
                .publish(EventKind::AccountUpdated {
                    id: moved.id.clone(),
                })
                .await?;
            tracing::info!(account = %moved.id, carried, "moved an account off a CLI's own directory; it needs to log in again");
        }
        Ok(())
    }

    /// Registers each machine-login vendor's own login (Antigravity, Cursor, CodeBuddy) as
    /// its one account, if it is logged in and no account uses that home yet (label
    /// 「本机登录」). Claude, Codex and Qoder are not registered from their CLI's own
    /// directory: their accounts are CrossAgents' own.
    pub async fn detect_defaults(&self) -> Result<(), CoreError> {
        use futures::{StreamExt, stream::FuturesUnordered};
        let mut existing = self.store().list_accounts().await?;
        let mut probes = FuturesUnordered::new();
        for (name, provider) in &self.providers {
            if provider.multi_account() {
                continue;
            }
            let Some(home) = provider.default_home() else {
                continue;
            };
            if existing.iter().any(|a| same_path(&a.home, &home)) {
                continue;
            }
            let probe = Account {
                api: None,
                egress: None,
                proxy: None,
                id: name.clone(),
                provider: name.clone(),
                label: String::new(),
                home: home.clone(),
                created_at: Utc::now(),
            };
            let probe_effective = self.with_effective_proxy(&probe);
            probes.push(async move { (name, provider.status(&probe_effective).await.logged_in, probe) });
        }
        // Register each login as soon as it answers. An unrelated slow quota/status
        // provider must not delay discovering another provider's accounts or models.
        while let Some((name, logged_in, probe)) = probes.next().await {
            if !logged_in || existing.iter().any(|a| same_path(&a.home, &probe.home)) {
                continue;
            }
            let id = if existing.iter().any(|a| a.id == *name) {
                format!("{name}-local")
            } else {
                name.clone()
            };
            let account = Account {
                id,
                label: MACHINE_LOGIN_LABEL.to_owned(),
                ..probe
            };
            self.store().insert_account(&account).await?;
            existing.push(account.clone());
            self.bus
                .publish(EventKind::AccountCreated { account })
                .await?;
        }
        Ok(())
    }

    /// Whether the hub may hold more than one account of `plugin`: `false` for a vendor that
    /// only has the machine's own login, and for a plugin without accounts.
    pub fn multi_account(&self, plugin: &str) -> bool {
        self.providers.get(plugin).is_some_and(|p| p.multi_account())
    }

    /// The one account of a machine-login vendor: the one on the CLI's own directory.
    async fn machine_login_id(&self, plugin: &str) -> Option<String> {
        let home = self.providers.get(plugin)?.default_home()?;
        self.store()
            .list_accounts()
            .await
            .ok()?
            .into_iter()
            .find(|a| a.provider == plugin && same_path(&a.home, &home))
            .map(|a| a.id)
    }

    /// A directory for a new home of account `id` that holds nothing yet:
    /// `<data>/accounts/<id>`, or the first of `<id>-2`, `<id>-3`, … when that one is taken.
    fn fresh_home(&self, id: &str) -> PathBuf {
        let empty = |dir: &Path| {
            std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
        };
        let first = self.root.join(id);
        if !first.exists() || empty(&first) {
            return first;
        }
        (2..)
            .map(|n| self.root.join(format!("{id}-{n}")))
            .find(|dir| !dir.exists() || empty(dir))
            .expect("an unbounded range finds a free directory")
    }

    /// Drops what the hub cached about an account.
    fn forget_account_state(&self, id: &str) {
        self.statuses.lock().unwrap().remove(id);
        self.model_reads.lock().unwrap().entries.remove(id);
        self.observed.lock().unwrap().remove(id);
        self.refresh_attempts.lock().unwrap().remove(id);
        self.default_models.lock().unwrap().remove(id);
        self.egress_blocks.lock().unwrap().remove(id);
    }

    /// The account an agent runs on: the one it names, else its provider's preferred one
    /// ([`Self::preferred_account_id`]). A vendor that only has the machine's login has just
    /// that account, whatever the agent names (an older version could bind it to another).
    /// `None` for a plugin that has no accounts (a custom ACP agent) or a provider with none
    /// yet.
    pub async fn account_for(&self, agent: &Agent) -> Option<String> {
        if self.providers.get(&agent.plugin).is_some_and(|p| !p.multi_account()) {
            return self.machine_login_id(&agent.plugin).await;
        }
        if let Some(id) = account_of(agent) {
            return Some(id);
        }
        self.preferred_account_id(&agent.plugin).await
    }

    /// The account of `plugin` an agent without one of its own runs on: a logged-in one first
    /// (one that has not been read yet is read now), one that is not paused for risk before
    /// one that is; else the first of them. `None` when the provider has no account.
    pub async fn preferred_account_id(&self, plugin: &str) -> Option<String> {
        if !self.providers.get(plugin)?.multi_account() {
            return self.machine_login_id(plugin).await;
        }
        let matching: Vec<Account> = self
            .store()
            .list_accounts()
            .await
            .ok()?
            .into_iter()
            .filter(|a| a.provider == plugin)
            .collect();
        let mut logged_in = Vec::new();
        for account in &matching {
            let cached = self
                .statuses
                .lock()
                .unwrap()
                .get(&account.id)
                .map(|(_, status)| status.logged_in);
            let signed = match cached {
                Some(signed) => signed,
                // Not read yet: read now, but not for longer than a start may wait.
                None => tokio::time::timeout(PREFERRED_READ_WAIT, self.status(&account.id))
                    .await
                    .is_ok_and(|read| read.is_ok_and(|status| status.logged_in)),
            };
            if signed {
                logged_in.push(account);
            }
        }
        let calm = |a: &&Account| !self.is_at_risk(&a.id);
        logged_in
            .iter()
            .copied()
            .find(calm)
            .or_else(|| logged_in.first().copied())
            .or_else(|| matching.iter().find(calm))
            .or_else(|| matching.first())
            .map(|a| a.id.clone())
    }

    /// Records the quota an agent saw. Returns the account it belongs to when the figures
    /// changed.
    async fn observe(&self, agent: AgentId, limits: &RateLimits) -> Option<String> {
        let agent = self.store().get_agent(&AgentKey::Id(agent)).await.ok()?;
        let id = self.account_for(&agent).await?;
        // A relay has no plan or quota: what a session reports about limits is not shown as one.
        if self
            .store()
            .get_account(&id)
            .await
            .is_ok_and(|account| account.api.is_some())
        {
            return None;
        }
        let changed = {
            let mut observed = self.observed.lock().unwrap();
            // A per-call update names only the limit in use: merge it into what a full read
            // reported, by limit id; reset credits stay until a read brings new ones.
            let merged = match observed.get(&id) {
                Some(old) => {
                    let mut merged = limits.clone();
                    let mut groups = old.limits.by_limit.clone();
                    for group in &limits.by_limit {
                        match groups.iter_mut().find(|g| g.id == group.id) {
                            Some(slot) => *slot = group.clone(),
                            None => groups.push(group.clone()),
                        }
                    }
                    merged.by_limit = groups;
                    if merged.reset_credits.is_none() {
                        merged.reset_credits = old.limits.reset_credits.clone();
                    }
                    merged
                }
                None => limits.clone(),
            };
            let changed = observed
                .get(&id)
                .is_none_or(|old| old.limits != merged || old.refusal.is_some());
            let top_group = if limits.by_limit.len() == 1
                && !limits.windows.is_empty()
                && limits.by_limit[0].windows == limits.windows
            {
                Some(limits.by_limit[0].id.clone())
            } else {
                None
            };
            observed.insert(
                id.clone(),
                Observation {
                    at: Utc::now(),
                    limits: merged,
                    top_group,
                    refusal: None,
                },
            );
            changed
        };
        // The vendor's wording for why it refused can name an identity or human check; a
        // quota refusal ("rate limit", "overloaded") is not a risk signal and says None.
        if let Some(signal) = limits
            .reached
            .as_deref()
            .and_then(crossagents_orchestrator::risk::classify_refusal)
        {
            // This stops the calling agent too, on the way out.
            self.record_risk(&id, signal).await;
        }
        changed.then_some(id)
    }

    pub(crate) fn store(&self) -> &Arc<dyn Store> {
        self.bus.store()
    }

    pub fn provider_names(&self) -> Vec<String> {
        self.providers.keys().cloned().collect()
    }

    /// Whether `plugin` runs on accounts the hub manages (Claude, Codex); others need none.
    pub fn manages(&self, plugin: &str) -> bool {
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

    pub async fn create(&self, req: CreateAccountRequest) -> Result<Account, CoreError> {
        let _creating = self.creating.lock().await;
        validate_slug(&req.id)?;
        let provider = self.provider(&req.provider)?;
        if req.api.is_some() && !matches!(req.provider.as_str(), "claude" | "codex") {
            return Err(CoreError::Conflict(
                "中转账号只支持 Claude 和 Codex".into(),
            ));
        }
        // A vendor that only has the machine's login has that one account: a second one is
        // refused, and the first is the machine login itself, not a home of its own.
        let machine_login = !provider.multi_account();
        if machine_login {
            let vendor = capitalize(&req.provider);
            let taken = self
                .store()
                .list_accounts()
                .await?
                .iter()
                .any(|a| a.provider == req.provider);
            let default_home = provider.default_home();
            if taken || req.home.is_some() || req.api.is_some() || default_home.is_none() {
                return Err(CoreError::Conflict(crossagents_core::machine_login_only_message(
                    &vendor,
                )));
            }
        }
        let home = match (req.home, machine_login) {
            (_, true) => provider.default_home().expect("checked above"),
            (Some(home), false) => PathBuf::from(home),
            (None, false) => self.root.join(&req.id),
        };
        // Every Claude, Codex and Qoder account has a home of CrossAgents' own: the CLI's
        // directory in the person's profile is never one's, whether it is named here or
        // reached by a link.
        if !machine_login
            && provider
                .user_homes()
                .iter()
                .any(|own| same_path(own, &home))
        {
            return Err(CoreError::Conflict(format!(
                "不能把 {} 自己的目录（{}）用作账号目录：账号只用 CrossAgents 自己的目录",
                capitalize(&req.provider),
                home.display()
            )));
        }
        let api = match &req.api {
            Some(api) => Some(validated_api(api)?),
            None => None,
        };
        if !machine_login {
            std::fs::create_dir_all(&home).map_err(|e| {
                CoreError::Storage(format!("cannot create {}: {e}", home.display()))
            })?;
        }
        let account = Account {
            api: api.as_ref().map(|(api, _)| api.clone()),
            egress: None,
            proxy: None,
            label: req.label.unwrap_or_else(|| {
                if machine_login {
                    MACHINE_LOGIN_LABEL.to_owned()
                } else {
                    req.id.clone()
                }
            }),
            id: req.id,
            provider: req.provider,
            home,
            created_at: Utc::now(),
        };
        if let Some((_, key)) = &api {
            crossagents_core::write_api_key(&account.home, key)
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?;
        }
        if let Err(err) = self.store().insert_account(&account).await {
            if account.api.is_some() {
                crossagents_core::remove_api_key(&account.home);
            }
            return Err(err);
        }
        self.bus
            .publish(EventKind::AccountCreated {
                account: account.clone(),
            })
            .await?;
        Ok(account)
    }

    /// Edits an account's display label and/or renames its id atomically, and for a relay
    /// account its endpoint, key and model list. A key that is left out stays as it is.
    pub async fn update(&self, id: &str, req: UpdateAccountRequest) -> Result<Account, CoreError> {
        let _creating = self.creating.lock().await;
        let current = self.store().get_account(id).await?;
        let new_id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&current.id)
            .to_owned();
        let new_label = req
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&current.label)
            .to_owned();
        // Checked before anything changes; the key is stored first and the rest follows.
        let (api, new_key) = match &req.api {
            Some(change) => {
                let (api, key) = updated_api(&current, change)?;
                (Some(api), key)
            }
            None => (current.api.clone(), None),
        };
        if let Some(key) = &new_key {
            crossagents_core::write_api_key(&current.home, key)
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?;
        }

        if new_id == current.id {
            let mut updated = current;
            updated.label = new_label;
            updated.api = api;
            self.store().update_account(&updated).await?;
            if req.api.is_some() {
                self.forget_account_state(&updated.id);
            }
            self.bus
                .publish(EventKind::AccountUpdated {
                    id: updated.id.clone(),
                })
                .await?;
            self.bus
                .publish(EventKind::AccountQuotaUpdated {
                    id: updated.id.clone(),
                })
                .await?;
            return Ok(updated);
        }

        validate_slug(&new_id)?;
        if self.logins.lock().await.contains_key(id) {
            return Err(CoreError::Conflict(
                "该账号正在登录中，请先完成登录再修改账号 ID".into(),
            ));
        }
        for agent in self.store().list_agents().await? {
            if agent.status == AgentStatus::Running
                && self.account_for(&agent).await.as_deref() == Some(id)
            {
                return Err(CoreError::Conflict(format!(
                    "账号正被运行中的会话「{}」使用，请先停止该会话再修改账号 ID",
                    agent.name
                )));
            }
        }
        if self.store().get_account(&new_id).await.is_ok() {
            return Err(CoreError::Conflict(format!("账号 ID {new_id:?} 已存在")));
        }

        let managed_old = self.root.join(id);
        let mut updated = current.clone();
        updated.id = new_id.clone();
        updated.label = new_label;
        updated.api = api;
        let mut renamed_dir: Option<(PathBuf, PathBuf)> = None;
        if same_path(&current.home, &managed_old) {
            let new_home = self.root.join(&new_id);
            if new_home.exists() {
                return Err(CoreError::Conflict(format!(
                    "目标账号目录已存在：{}",
                    new_home.display()
                )));
            }
            if current.home.exists() {
                std::fs::rename(&current.home, &new_home).map_err(|e| {
                    CoreError::Storage(format!("无法重命名账号目录：{}", e))
                })?;
                renamed_dir = Some((current.home.clone(), new_home.clone()));
            } else {
                std::fs::create_dir_all(&new_home).map_err(|e| {
                    CoreError::Storage(format!("无法创建目标账号目录：{}", e))
                })?;
            }
            updated.home = new_home;
        }

        if let Err(err) = self.store().rename_account(id, &updated).await {
            if let Some((old_dir, new_dir)) = renamed_dir {
                let _ = std::fs::rename(&new_dir, &old_dir);
            }
            return Err(err);
        }

        migrate_map_key(&mut self.statuses.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.observed.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.refresh_attempts.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.default_models.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.fingerprint_proxy.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.risk.lock().unwrap(), id, &new_id);
        migrate_map_key(&mut self.egress_blocks.lock().unwrap(), id, &new_id);
        self.model_reads.lock().unwrap().entries.remove(id);
        if req.api.is_some() {
            self.statuses.lock().unwrap().remove(&new_id);
        }

        self.bus
            .publish(EventKind::AccountRemoved { id: id.to_owned() })
            .await?;
        self.bus
            .publish(EventKind::AccountCreated {
                account: updated.clone(),
            })
            .await?;
        Ok(updated)
    }

    /// Forgets the account. Its files stay on disk, except a relay key, which goes. Nothing of
    /// the person's own directories is touched: no account lives there.
    pub async fn remove(&self, id: &str) -> Result<(), CoreError> {
        let account = self.store().get_account(id).await.ok();
        self.store().delete_account(id).await?;
        if let Some(account) = account.filter(|a| a.api.is_some()) {
            crossagents_core::remove_api_key(&account.home);
        }
        self.statuses.lock().unwrap().remove(id);
        self.model_reads.lock().unwrap().entries.remove(id);
        self.egress_blocks.lock().unwrap().remove(id);
        if let Some(mut login) = self.logins.lock().await.remove(id) {
            login.kill();
        }
        self.bus
            .publish(EventKind::AccountRemoved { id: id.to_owned() })
            .await?;
        Ok(())
    }

    fn apply_observed(&self, id: &str, status: &mut AccountStatus) {
        let observed = self.observed.lock().unwrap().get(id).cloned();
        if let Some(observation) = observed
            && status.as_of.is_none_or(|as_of| observation.at > as_of)
        {
            let at = observation.at;
            let limits = observation.limits;
            status.rate_limits = limits.windows;
            if limits.credits.is_some() {
                status.credits = limits.credits;
            }
            if limits.plan.is_some() {
                status.plan = limits.plan;
            }
            status.limit_reached = limits.reached.is_some();
            status.limits = limits.by_limit;
            status.reset_credits = limits.reset_credits.unwrap_or_default();
            status.source = Some(DataSource::Live);
            status.as_of = Some(at);
            status.note = None;
        }
    }

    /// Bounded status read for `/v1/quota`: returns cached status immediately (refreshing
    /// stale entries in the background) and waits at most [`OVERVIEW_PROBE_WAIT`] on a cold
    /// account before handing back a probing placeholder and letting background SSE finish.
    pub async fn status_for_overview(&self, id: &str) -> Result<AccountStatus, CoreError> {
        if let Some(reason) = self.risk_reason(id) {
            let cached = self
                .statuses
                .lock()
                .unwrap()
                .get(id)
                .map(|(_, status)| status.clone());
            return Ok(cached.unwrap_or_else(|| paused_status(reason)));
        }
        let account = self.store().get_account(id).await?;
        if let Err(err) = self.ensure_usable_proxy(&account, None) {
            return Ok(paused_status(err.to_string()));
        }
        let provider = self.provider(&account.provider)?.clone();
        let relay = account.api.is_some();
        let cached = self.statuses.lock().unwrap().get(id).cloned();
        let mut status = match cached {
            Some((read_at, status)) => {
                if read_at.elapsed() >= STATUS_TTL {
                    self.refresh_status_throttled(account, provider);
                }
                status
            }
            None => {
                self.refresh_status(account, provider);
                let deadline = Instant::now() + OVERVIEW_PROBE_WAIT;
                loop {
                    if let Some((_, status)) = self.statuses.lock().unwrap().get(id).cloned() {
                        break status;
                    }
                    if Instant::now() >= deadline {
                        break AccountStatus {
                            logged_in: false,
                            auth_mode: None,
                            email: None,
                            plan: None,
                            subscription_until: None,
                            rate_limits: Vec::new(),
                            limit_reached: false,
                            credits: None,
                            limits: Vec::new(),
                            reset_credits: Vec::new(),
                            source: None,
                            as_of: None,
                            note: Some("正在后台检测账号状态与额度…".to_owned()),
                            login_unknown: false,
                        };
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        };
        if !relay {
            self.apply_observed(id, &mut status);
        }
        Ok(status)
    }

    /// Bounded model list read for `/v1/quota` so one hanging CLI never stalls overview loads.
    pub async fn models_for_overview(
        &self,
        id: &str,
    ) -> Result<Vec<crossagents_core::ModelInfo>, CoreError> {
        match tokio::time::timeout(OVERVIEW_PROBE_WAIT, self.models(id)).await {
            Ok(result) => result,
            Err(_) => Ok(Vec::new()),
        }
    }

    /// The provider's view of the account, with the quota agents reported since if that is
    /// newer. The last read is served at once; when it is older than [`STATUS_TTL`] a new one
    /// starts in the background (one per account) and `account.quota_updated` says when it
    /// changed something. Only an account's first read is waited for.
    pub async fn status(&self, id: &str) -> Result<AccountStatus, CoreError> {
        // A paused account is never probed again: serve the last read, else a paused stub.
        // Reading it again would be exactly the retry the breaker exists to stop.
        if let Some(reason) = self.risk_reason(id) {
            let cached = self
                .statuses
                .lock()
                .unwrap()
                .get(id)
                .map(|(_, status)| status.clone());
            return Ok(cached.unwrap_or_else(|| paused_status(reason)));
        }
        let account = self.store().get_account(id).await?;
        let provider = self.provider(&account.provider)?.clone();
        let relay = account.api.is_some();
        let cached = self.statuses.lock().unwrap().get(id).cloned();
        let mut status = match cached {
            Some((read_at, status)) => {
                if read_at.elapsed() >= STATUS_TTL {
                    self.refresh_status(account, provider);
                }
                status
            }
            None => {
                self.ensure_usable_proxy(&account, None)?;
                let effective = self.with_effective_proxy(&account);
                let fresh = provider.status(&effective).await;
                let (status, _, signal) = record_status(&self.statuses, id, fresh);
                if let Some(signal) = signal {
                    self.record_risk(id, signal).await;
                }
                status
            }
        };
        if !relay {
            self.apply_observed(id, &mut status);
        }
        Ok(status)
    }

    /// Whether the account has quota left (docs/tasks/DOGFOOD.md §5), from what is already
    /// known: the cached status and what agents reported since. Never waits for a provider;
    /// an account read for the first time is `Unknown` and a read starts in the background.
    pub async fn health(&self, id: &str, model: Option<&str>) -> Health {
        self.fit(id, model).await.health
    }

    /// What routing weighs an account by, from what is already known (see [`Fit`]).
    pub async fn fit(&self, id: &str, model: Option<&str>) -> Fit {
        // A paused account is out of the running, whatever its quota says.
        if let Some(reason) = self.risk_reason(id) {
            return Fit {
                health: Health::Exhausted(reason.clone()),
                at_risk: Some(reason),
                ..Fit::unknown()
            };
        }
        let Ok(account) = self.store().get_account(id).await else {
            return Fit::unknown();
        };
        let cached = self.statuses.lock().unwrap().get(id).cloned();
        let observed = self.observed.lock().unwrap().get(id).cloned();
        if cached
            .as_ref()
            .is_none_or(|(read_at, _)| read_at.elapsed() >= STATUS_TTL)
            && let Ok(provider) = self.provider(&account.provider)
        {
            self.refresh_status_throttled(account.clone(), provider.clone());
        }
        let mut windows = Vec::new();
        let mut groups = Vec::new();
        let mut reached = None;
        let mut top_group = None;
        let mut refusal = None;
        let mut credits = None;
        if let Some((_, status)) = &cached {
            windows.extend(status.rate_limits.iter().cloned());
            groups = status.limits.clone();
            top_group = matching_top_group(&windows, &groups);
            if status.limit_reached {
                reached = Some("limit reached".to_owned());
            }
            credits = status.credits.clone();
        }
        // What an agent saw last wins over an older read.
        if let Some(observation) = &observed
            && cached
                .as_ref()
                .is_none_or(|(_, s)| s.as_of.is_none_or(|as_of| observation.at > as_of))
        {
            let limits = &observation.limits;
            windows = limits.windows.clone();
            groups = limits.by_limit.clone();
            reached = limits.reached.clone();
            top_group = observation.top_group.clone();
            refusal = observation.refusal.clone();
            if limits.credits.is_some() {
                credits = limits.credits.clone();
            }
        }
        if cached.is_none() && observed.is_none() {
            return Fit::unknown();
        }
        // A Cursor refusal does not say which pool ran out: it is not the whole account.
        if account.provider == "cursor" {
            if refusal.take().is_some() {
                reached = None;
            }
        }
        let default_model = self.default_models.lock().unwrap().get(id).cloned();
        let model = model
            .filter(|m| !matches!(*m, "" | "default" | "auto"))
            .or(default_model.as_deref());
        let health = judge_for_model_with_top(
            &windows,
            &groups,
            model,
            reached.as_deref(),
            credits.as_ref(),
            top_group.as_deref(),
            refusal.as_deref(),
            &account.provider,
        );
        let now = Utc::now();
        let running: Vec<&crossagents_core::RateWindow> = windows
            .iter()
            .filter(|w| w.resets_at.is_none_or(|at| at > now))
            .collect();
        let fullest = running
            .iter()
            .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
        let resets_at = running.iter().filter_map(|w| w.resets_at).min();
        // A window that resets soon with most of it unused is about to be lost
        // (magpie-lancer §2.5): the run's lead can still put work on it.
        let expiring = expiring_of(&windows);
        Fit {
            health,
            fullest: fullest.map(|w| w.used_percent),
            fullest_window: fullest.map(|w| w.name.clone()),
            resets_at,
            failed: refusal.is_some(),
            expiring,
            at_risk: None,
        }
    }

    /// Like [`Self::fit`], but an account nothing is known about is read once first, so
    /// routing can weigh its quota instead of guessing (magpie-lancer §2.2: an account
    /// whose quota is unknown gets one try, which also learns what it has left).
    pub async fn weigh(&self, id: &str, model: Option<&str>) -> Fit {
        // Never probe a paused account: reading it again is a retry it must not get.
        if let Some(reason) = self.risk_reason(id) {
            return Fit {
                health: Health::Exhausted(reason.clone()),
                at_risk: Some(reason),
                ..Fit::unknown()
            };
        }
        let unknown = {
            let statuses = self.statuses.lock().unwrap();
            let observed = self.observed.lock().unwrap();
            !statuses.contains_key(id) && !observed.contains_key(id)
        };
        if unknown {
            // The blocking read goes in the cache, so the `fit` below starts no other.
            let _ = self.status(id).await;
        }
        self.fit(id, model).await
    }

    /// Marks the account as out of quota now (an agent on it was refused).
    pub fn mark_reached(&self, id: &str, why: &str) {
        let mut observed = self.observed.lock().unwrap();
        let mut limits = observed
            .get(id)
            .map(|o| o.limits.clone())
            .unwrap_or_default();
        let top_group = observed.get(id).and_then(|o| o.top_group.clone());
        limits.reached = Some(why.to_owned());
        observed.insert(
            id.to_owned(),
            Observation {
                at: Utc::now(),
                limits,
                top_group,
                refusal: Some(why.to_owned()),
            },
        );
    }

    /// Why the account is paused for risk, if it is: the note a person reads.
    pub fn risk_reason(&self, id: &str) -> Option<String> {
        self.risk
            .lock()
            .unwrap()
            .get(id)
            .filter(|health| health.is_paused())
            .and_then(|health| health.pause_reason.clone())
    }

    /// Whether the account paused itself on a risk signal.
    pub fn is_at_risk(&self, id: &str) -> bool {
        self.risk
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(crossagents_core::Health::is_paused)
    }

    /// Why a session on the account is held until a person confirms the exit country
    /// change, if one is pending: the reason the GUI shows.
    pub fn egress_block(&self, id: &str) -> Option<String> {
        self.egress_blocks.lock().unwrap().get(id).cloned()
    }

    /// Records one risk signal for the account and pauses it when
    /// [`crossagents_orchestrator::risk`] says the threshold is crossed. A paused account
    /// stops its agents and is never retried; this returns the reason on the call that
    /// tripped it, `None` otherwise.
    pub async fn record_risk(
        &self,
        id: &str,
        signal: crossagents_orchestrator::risk::Signal,
    ) -> Option<String> {
        record_risk_signal(&self.bus, &self.risk, id, signal).await
    }

    /// Marks the account at risk: it is paused (only a person can re-arm it) and every agent
    /// bound to it is stopped. Nothing here retries, reconnects or moves the work to another
    /// account: a session that keeps going only deepens the profile the vendor already
    /// doubts (docs/ACCOUNT-RISK.md 「风控熔断」).
    pub async fn mark_at_risk(&self, id: &str, why: &str) {
        pause_and_stop(&self.bus, &self.risk, id, why).await;
    }

    /// A person re-arms the account by hand; nothing else clears a risk pause. The signals
    /// counted so far go with it, and so does the last read: the next one is fresh, so what
    /// the person sees after re-arming is the account as it is now. Returns whether it was
    /// paused.
    pub async fn clear_risk(&self, id: &str) -> bool {
        let was = self.risk.lock().unwrap().remove(id).is_some_and(|h| h.is_paused());
        self.statuses.lock().unwrap().remove(id);
        self.refresh_attempts.lock().unwrap().remove(id);
        let _ = self
            .bus
            .publish(EventKind::AccountQuotaUpdated { id: id.to_owned() })
            .await;
        was
    }

    fn refresh_status_throttled(&self, account: Account, provider: Arc<dyn AccountProvider>) {
        let mut attempts = self.refresh_attempts.lock().unwrap();
        if attempts
            .get(&account.id)
            .is_some_and(|at| at.elapsed() < STATUS_TTL)
        {
            return;
        }
        attempts.insert(account.id.clone(), Instant::now());
        drop(attempts);
        self.refresh_status(account, provider);
    }

    /// Reads `account`'s status in the background, unless a read is already running.
    fn refresh_status(&self, account: Account, provider: Arc<dyn AccountProvider>) {
        if self.ensure_usable_proxy(&account, None).is_err() {
            return;
        }
        if !self.refreshing.lock().unwrap().insert(account.id.clone()) {
            return;
        }
        let account = self.with_effective_proxy(&account);
        let statuses = self.statuses.clone();
        let refreshing = self.refreshing.clone();
        let bus = self.bus.clone();
        let defaults = self.default_models.clone();
        let risk = self.risk.clone();
        tokio::spawn(async move {
            let fresh = provider.status(&account).await;
            let (_, changed, signal) = record_status(&statuses, &account.id, fresh);
            if let Some(signal) = signal {
                // A login that fell away is a risk signal: pause and stop, never retry.
                record_risk_signal(&bus, &risk, &account.id, signal).await;
            }
            refreshing.lock().unwrap().remove(&account.id);
            if changed {
                let _ = bus
                    .publish(EventKind::AccountQuotaUpdated {
                        id: account.id.clone(),
                    })
                    .await;
            }
            // Claude's initialize list is explicitly default-first; aliases such as
            // `default` do not identify a model and must not exclude other groups.
            if account.provider == "claude" {
                let models = provider.models(&account).await;
                let resolved = models
                    .first()
                    .map(|m| m.id.as_str())
                    .filter(|m| !matches!(*m, "" | "default" | "auto"));
                let mut defaults = defaults.lock().unwrap();
                match resolved {
                    Some(model) => {
                        defaults.insert(account.id, model.to_owned());
                    }
                    None => {
                        defaults.remove(&account.id);
                    }
                }
            }
        });
    }

    pub async fn models(&self, id: &str) -> Result<Vec<crossagents_core::ModelInfo>, CoreError> {
        let account = self.store().get_account(id).await?;
        self.ensure_usable_proxy(&account, None)?;
        let effective = self.with_effective_proxy(&account);
        let models = self.provider(&account.provider)?.models(&effective).await;
        for model in &models {
            self.store()
                .clear_unavailable_model(&account.provider, &account.id, &model.id)
                .await?;
        }
        Ok(models)
    }

    /// The model ids `plugin`'s logins report, each once, in the order the first login to
    /// report it lists them. Empty when the plugin has no accounts or none reported yet.
    pub async fn offered_models(&self, plugin: &str) -> Vec<String> {
        let Ok(provider) = self.provider(plugin).cloned() else {
            return Vec::new();
        };
        let Ok(accounts) = self.store().list_accounts().await else {
            return Vec::new();
        };
        let mut models: Vec<String> = Vec::new();
        for account in accounts.into_iter().filter(|a| a.provider == plugin) {
            let account = self.with_effective_proxy(&account);
            let identity = model_identity(&account);
            let mut reads = self.model_reads.lock().unwrap();
            if reads
                .entries
                .get(&account.id)
                .is_some_and(|r| r.identity != identity)
            {
                reads.entries.remove(&account.id);
            }
            if let Some(read) = reads.entries.get(&account.id) {
                for model in &read.models {
                    if !models.contains(model) {
                        models.push(model.clone());
                    }
                }
                if read.loading || read.at.elapsed() < STATUS_TTL {
                    continue;
                }
            }
            reads.next += 1;
            let ticket = reads.next;
            let (previous, previous_efforts, previous_speeds) = reads
                .entries
                .remove(&account.id)
                .map(|r| (r.models, r.efforts, r.speeds))
                .unwrap_or_default();
            reads.entries.insert(
                account.id.clone(),
                ModelRead {
                    identity,
                    ticket,
                    at: Instant::now(),
                    loading: true,
                    models: previous,
                    efforts: previous_efforts,
                    speeds: previous_speeds,
                },
            );
            drop(reads);
            let provider = provider.clone();
            let cache = self.model_reads.clone();
            let bus = self.bus.clone();
            tokio::spawn(async move {
                // No vendor CLI or network query is on GET /plugins' critical path.
                let result =
                    tokio::time::timeout(Duration::from_secs(30), provider.models(&account)).await;
                let changed = {
                    let mut reads = cache.lock().unwrap();
                    let Some(read) = reads
                        .entries
                        .get_mut(&account.id)
                        .filter(|r| r.ticket == ticket)
                    else {
                        return;
                    };
                    read.loading = false;
                    read.at = Instant::now();
                    match result {
                        Ok(result) => {
                            let mut ids = Vec::with_capacity(result.len());
                            let mut efforts = std::collections::BTreeMap::new();
                            let mut speeds = std::collections::BTreeMap::new();
                            for m in result {
                                if let Some(levels) = m.efforts {
                                    efforts.insert(m.id.clone(), levels);
                                }
                                if !m.speeds.is_empty() {
                                    speeds.insert(m.id.clone(), m.speeds);
                                }
                                ids.push(m.id);
                            }
                            let changed = read.models != ids
                                || read.efforts != efforts
                                || read.speeds != speeds;
                            read.models = ids;
                            read.efforts = efforts;
                            read.speeds = speeds;
                            changed
                        }
                        Err(_) => false,
                    }
                };
                if changed {
                    let _ = bus
                        .publish(EventKind::AccountQuotaUpdated { id: account.id })
                        .await;
                }
            });
        }
        models
    }

    /// Per-model reasoning effort levels reported by `plugin`'s cached account model lists.
    /// Non-blocking: reads what `offered_models` already cached; first account to report a
    /// model wins.
    pub async fn offered_model_efforts(
        &self,
        plugin: &str,
    ) -> std::collections::BTreeMap<String, Vec<String>> {
        let Ok(accounts) = self.store().list_accounts().await else {
            return std::collections::BTreeMap::new();
        };
        let reads = self.model_reads.lock().unwrap();
        let mut by_model = std::collections::BTreeMap::new();
        for account in accounts.into_iter().filter(|a| a.provider == plugin) {
            let account = self.with_effective_proxy(&account);
            let identity = model_identity(&account);
            let Some(read) = reads
                .entries
                .get(&account.id)
                .filter(|r| r.identity == identity)
            else {
                continue;
            };
            for (model, levels) in &read.efforts {
                by_model
                    .entry(model.clone())
                    .or_insert_with(|| levels.clone());
            }
        }
        by_model
    }

    /// Per-model speed tiers reported by `plugin`'s cached account model lists, read the way
    /// [`Self::offered_model_efforts`] reads efforts: first account to report a model wins.
    /// A model with no tier is not in the map.
    pub async fn offered_model_speeds(
        &self,
        plugin: &str,
    ) -> std::collections::BTreeMap<String, Vec<crossagents_core::ModelSpeed>> {
        let Ok(accounts) = self.store().list_accounts().await else {
            return std::collections::BTreeMap::new();
        };
        let reads = self.model_reads.lock().unwrap();
        let mut by_model = std::collections::BTreeMap::new();
        for account in accounts.into_iter().filter(|a| a.provider == plugin) {
            let account = self.with_effective_proxy(&account);
            let identity = model_identity(&account);
            let Some(read) = reads
                .entries
                .get(&account.id)
                .filter(|r| r.identity == identity)
            else {
                continue;
            };
            for (model, speeds) in &read.speeds {
                by_model
                    .entry(model.clone())
                    .or_insert_with(|| speeds.clone());
            }
        }
        by_model
    }

    /// Environment for an agent: account isolation env, resolved proxy (`agent.config.proxy` >
    /// `account.proxy` > Hub `default_proxy` > auto/system), plus fail-closed `ProxyOnly` egress
    /// marker whenever an explicit proxy URL is active (otherwise `AllowDirect` after
    /// [`Self::verify_session_exit`] checked CN-direct rules).
    pub async fn agent_env(&self, agent: &Agent) -> Result<Vec<(String, String)>, CoreError> {
        let agent_proxy = agent
            .config
            .get("proxy")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut resolved_proxy = agent_proxy.map(str::to_owned);
        // The account the agent names, else its provider's preferred one. A plugin that has
        // accounts and none of them to run on refuses to start: it never falls back to the
        // CLI's own login in the person's profile.
        let account_obj: Option<Account> = match self.account_for(agent).await {
            Some(id) => Some(self.store().get_account(&id).await?),
            // A vendor that only has the machine's login runs on it without an account, as
            // before: the account is only how it is listed.
            None if self.multi_account(&agent.plugin) => {
                return Err(CoreError::Conflict(format!(
                    "先在 设置 → 账号 里登录一个 {} 账号",
                    capitalize(&agent.plugin)
                )));
            }
            None => None,
        };
        let mut env = match &account_obj {
            Some(account) => {
                let mut env = self.provider(&account.provider)?.agent_env(account);
                if agent_proxy.is_none()
                    && let Some(proxy) = self.effective_proxy_for(account)
                {
                    apply_proxy_pairs(&mut env, &proxy);
                    resolved_proxy = Some(proxy);
                }
                env
            }
            None => {
                let mut env = Vec::new();
                if agent_proxy.is_none()
                    && let Some(proxy) = self.network.default_proxy()
                {
                    apply_proxy_pairs(&mut env, &proxy);
                    resolved_proxy = Some(proxy);
                }
                env
            }
        };
        if let Some(proxy) = agent_proxy {
            apply_proxy_pairs(&mut env, proxy);
        }
        let explicit_proxy = agent_proxy.map(str::to_owned).or(resolved_proxy);
        if let Some(account) = account_obj.as_ref() {
            let usable = proxy_usable(
                explicit_proxy.as_deref(),
                crossagents_drivers::process::effective_proxy_url(&[]).is_some(),
            );
            if let Some(err) = proxy_only_refusal(account, usable) {
                return Err(err);
            }
        }
        let policy = if crossagents_drivers::process::is_explicit_proxy_url(explicit_proxy.as_deref()) {
            match account_obj.as_ref().and_then(|a| a.egress) {
                Some(EgressPolicy::AllowDirect) => EgressPolicy::AllowDirect,
                _ => EgressPolicy::ProxyOnly,
            }
        } else if explicit_proxy
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("direct"))
        {
            EgressPolicy::AllowDirect
        } else if crossagents_drivers::process::effective_proxy_url(&[]).is_some() {
            account_obj
                .as_ref()
                .map(|a| self.egress_for(a))
                .unwrap_or_else(|| EgressPolicy::default_for_provider(&agent.plugin))
        } else {
            EgressPolicy::AllowDirect
        };
        env.push((EGRESS_ENV.to_owned(), policy.as_str().to_owned()));
        Ok(env)
    }

    /// What an agent on a remote node gets of its account's environment: a relay account's
    /// endpoint and key (the node's drivers turn them into the same CLI setup as here). A
    /// login account's home is a directory on this machine, so nothing of it travels: the
    /// node runs its own CLI with the logins it has. The key is only ever in this
    /// environment, never in a response or event.
    pub async fn remote_env(&self, agent: &Agent) -> Vec<(String, String)> {
        const RELAY_NAMES: [&str; 4] = [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            crossagents_core::RELAY_BASE_URL_ENV,
            crossagents_core::RELAY_KEY_ENV,
        ];
        let Some(id) = account_of(agent) else {
            return Vec::new();
        };
        let Ok(account) = self.store().get_account(&id).await else {
            return Vec::new();
        };
        if account.api.is_none() {
            return Vec::new();
        }
        let Ok(provider) = self.provider(&account.provider) else {
            return Vec::new();
        };
        provider
            .agent_env(&account)
            .into_iter()
            .filter(|(key, _)| RELAY_NAMES.contains(&key.as_str()))
            .collect()
    }

    /// Checks that `agent` may use the account it names.
    pub async fn check_binding(
        &self,
        agent_plugin: &str,
        account_id: &str,
    ) -> Result<(), CoreError> {
        let account = self.store().get_account(account_id).await?;
        if account.provider != agent_plugin {
            return Err(CoreError::Conflict(format!(
                "account {account_id:?} is a {} account; it cannot run a {agent_plugin} agent",
                account.provider
            )));
        }
        Ok(())
    }

    pub async fn usage(
        &self,
        id: &str,
        by: AccountUsageGroup,
    ) -> Result<AccountUsageResponse, CoreError> {
        let account = self.store().get_account(id).await?;
        self.ensure_usable_proxy(&account, None)?;
        let sessions = self.provider(&account.provider)?.sessions(&account).await?;
        let owners = if matches!(
            by,
            AccountUsageGroup::Agent | AccountUsageGroup::Role | AccountUsageGroup::Run
        ) {
            session_owners(self.store().as_ref()).await?
        } else {
            HashMap::new()
        };
        let mut groups: BTreeMap<String, TokenTotals> = BTreeMap::new();
        let mut total = TokenTotals::default();
        for session in &sessions {
            let ours = session.originator.as_deref() == Some(ORIGIN_CROSSAGENTS);
            let owner = owners.get(&session.session_id);
            let key = match by {
                AccountUsageGroup::Day => session
                    .started_at
                    .with_timezone(&Local)
                    .format("%Y-%m-%d")
                    .to_string(),
                AccountUsageGroup::Model => {
                    session.model.clone().unwrap_or_else(|| "unknown".into())
                }
                AccountUsageGroup::Origin => if ours {
                    "crossagents"
                } else {
                    "outside CrossAgents"
                }
                .into(),
                AccountUsageGroup::Agent => owner.map_or_else(|| outside(ours), |o| o.name.clone()),
                AccountUsageGroup::Role => {
                    owner.map_or_else(|| outside(ours), |o| role_name(o.role))
                }
                AccountUsageGroup::Run => owner
                    .and_then(|o| o.run)
                    .map_or_else(|| outside(ours), |r| r.to_string()),
            };
            groups.entry(key).or_default().add(&session.totals);
            total.add(&session.totals);
        }
        let mut rows: Vec<AccountUsageRow> = groups
            .into_iter()
            .map(|(key, totals)| AccountUsageRow {
                cache_hit_rate: totals.cache_hit_rate(),
                key,
                totals,
            })
            .collect();
        if by == AccountUsageGroup::Day {
            rows.reverse(); // newest day first
        }
        Ok(AccountUsageResponse {
            by,
            rows,
            total_cache_hit_rate: total.cache_hit_rate(),
            total,
        })
    }

    /// `GET /v1/usage/series` (see [`crate::usage_series`]): token use and cost day by day,
    /// across every account or one. An account whose logs cannot be read is reported in
    /// `sources` with its reason; the rest of the answer stands.
    pub(crate) async fn usage_series(
        &self,
        query: crate::usage_series::SeriesQuery,
    ) -> Result<UsageSeriesResponse, CoreError> {
        let picked: Vec<Account> = if query.source == "all" {
            self.store().list_accounts().await?
        } else {
            vec![self.store().get_account(&query.source).await?]
        };
        let owners = if matches!(query.group, UsageSeriesGroup::Agent | UsageSeriesGroup::Run) {
            session_owners(self.store().as_ref()).await?
        } else {
            HashMap::new()
        };
        let mut sources = Vec::with_capacity(picked.len());
        for account in &picked {
            // Each vendor's own logs, with every request timed where it records them.
            let sessions = match self.provider(&account.provider) {
                Ok(provider) => provider
                    .usage_sessions(account)
                    .await
                    .map_err(|err| err.to_string()),
                Err(err) => Err(err.to_string()),
            };
            sources.push(crate::usage_series::SourceData {
                id: account.id.clone(),
                label: if account.label.is_empty() {
                    account.id.clone()
                } else {
                    account.label.clone()
                },
                provider: account.provider.clone(),
                sessions,
            });
        }
        Ok(crate::usage_series::build(
            &query,
            &sources,
            &owners,
            Local::now().date_naive(),
            &|at| at.with_timezone(&Local).date_naive(),
        ))
    }

    /// Starts the provider's login tool for this account and returns the page to open.
    /// The outcome arrives later as `account.login_finished`.
    pub async fn login(&self, id: &str) -> Result<LoginStarted, CoreError> {
        let raw_account = self.store().get_account(id).await?;
        if raw_account.api.is_some() {
            return Err(CoreError::Conflict(
                "中转账号不用登录：在账号设置里填写或更换密钥".into(),
            ));
        }
        let account = self.with_effective_proxy(&raw_account);
        let provider = self.provider(&account.provider)?;
        if let Some(steps) = provider.manual_login(&account) {
            return Ok(LoginStarted {
                url: None,
                command: steps.join(" → "),
                manual: Some(steps),
            });
        }
        self.ensure_usable_proxy(&raw_account, None)?;
        let label = if account.label.trim().is_empty() {
            account.id.as_str()
        } else {
            account.label.as_str()
        };
        if let Some(probe) = self
            .network
            .enforce_cn_guard(
                &account.provider,
                label,
                self.echo_url(),
                account.proxy.as_deref(),
                account.egress == Some(EgressPolicy::AllowDirect),
            )
            .await?
        {
            self.record_exit_probe(&account.id, &probe).await;
        }
        let mut login = provider.login_command(&account);
        for (key, value) in &mut login.env {
            if crossagents_drivers::process::is_proxy_env_key(key) && !value.trim().is_empty() {
                *value = crossagents_drivers::socks5_bridge::resolve_cli_proxy(value).await?;
            }
        }
        let resolved_proxy = match account.proxy.as_deref() {
            Some(p) => Some(crossagents_drivers::socks5_bridge::resolve_cli_proxy(p).await?),
            None => match crossagents_drivers::process::effective_proxy_url(&[]) {
                Some(sys) => Some(crossagents_drivers::socks5_bridge::resolve_cli_proxy(&sys).await?),
                None => None,
            },
        };
        let (program, args) = login
            .command
            .split_first()
            .ok_or_else(|| CoreError::Agent("empty login command".into()))?;
        let display = login.command.join(" ");
        if let Some(mut old) = self.logins.lock().await.remove(id) {
            old.kill();
        }
        let program_path = resolve_program(program);
        let mut command = tokio::process::Command::new(&program_path);
        command.args(args).no_window();
        // Nothing of the person's own routing, credentials or config directories (cc switch, a
        // shell profile) reaches the login tool; what the account needs is set after.
        crossagents_drivers::process::strip_inherited_account_env(&mut command);
        for key in &login.env_remove {
            command.env_remove(key);
        }
        command.envs(&login.env);
        let login_env: Vec<(String, String)> = login
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crossagents_drivers::process::apply_cli_path_with_env(
            &mut command,
            &program_path,
            &login_env,
        );
        crossagents_drivers::process::apply_proxy_env(&mut command, resolved_proxy.as_deref());
        command
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .env("DISABLE_AUTOUPDATER", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let (mut child, tree) = spawn_tree(&mut command)
            .map_err(|e| CoreError::Agent(format!("cannot start `{display}`: {e}")))?;
        let mut lines_rx = output_lines(&mut child);
        let process = LoginProcess { child, tree };
        if let Some(page) = login.serves.clone() {
            return self
                .serve_login(
                    account,
                    provider.clone(),
                    process,
                    lines_rx,
                    Some(page),
                    display,
                )
                .await;
        }
        // The tool opened the browser itself: there is no page to hand out, only the
        // account to watch.
        if login.opens_browser {
            return self
                .serve_login(account, provider.clone(), process, lines_rx, None, display)
                .await;
        }
        let pid = process.child.id();
        self.logins.lock().await.insert(id.to_owned(), process);

        let mut url = None;
        let mut tail = Vec::new();
        let deadline = tokio::time::Instant::now() + LOGIN_URL_WAIT;
        while url.is_none() {
            match tokio::time::timeout_at(deadline, lines_rx.recv()).await {
                Ok(Some(line)) => {
                    url = find_url(&line);
                    tail.push(line);
                }
                _ => break,
            }
        }
        self.bus
            .publish(EventKind::AccountLoginPending {
                id: id.to_owned(),
                url: url.clone(),
            })
            .await?;

        // Wait for the login to finish in the background.
        let bus = self.bus.clone();
        let id_owned = id.to_owned();
        let provider = self.provider(&account.provider)?.clone();
        let logins = self.logins.clone();
        let statuses = self.statuses.clone();
        tokio::spawn(async move {
            let mut rest = Vec::new();
            let limit = tokio::time::sleep(LOGIN_LIMIT);
            tokio::pin!(limit);
            let timed_out = loop {
                tokio::select! {
                    line = lines_rx.recv() => match line {
                        Some(line) => rest.push(line),
                        None => break false,
                    },
                    () = &mut limit => break true,
                }
            };
            let login = {
                let mut logins = logins.lock().await;
                match logins.get(&id_owned) {
                    Some(login) if login.child.id() == pid => logins.remove(&id_owned),
                    _ => None, // replaced or cancelled
                }
            };
            let Some(mut login) = login else { return };
            if timed_out {
                login.kill();
                rest.push(format!(
                    "not logged in after {} minutes; the login was stopped",
                    LOGIN_LIMIT.as_secs() / 60
                ));
            }
            let exit = login.child.wait().await.ok();
            provider.forget_status(&account);
            let status = provider.status(&account).await;
            record_status(&statuses, &id_owned, status.clone());
            let ok = exit.is_some_and(|e| e.success()) && status.logged_in;
            let message = if ok {
                None
            } else {
                let all: Vec<&str> = tail.iter().chain(rest.iter()).map(String::as_str).collect();
                Some(all[all.len().saturating_sub(5)..].join("\n"))
            };
            let _ = bus
                .publish(EventKind::AccountLoginFinished {
                    id: id_owned,
                    ok,
                    message,
                })
                .await;
        });
        Ok(LoginStarted {
            url,
            command: display,
            manual: None,
        })
    }

    /// A login whose tool serves its page locally ([`LoginCommand::serves`]): waits until
    /// the page answers and returns it, then watches the account in the background and
    /// stops the server once it reports the login, the server stops, or
    /// [`LOGIN_LIMIT`] passes. Logging in again an account that already is logged in
    /// counts as done once a read sees it logged out and then in, else at the limit.
    ///
    /// `page` is `None` for a tool that opens the browser itself
    /// ([`LoginCommand::opens_browser`]): nothing to wait for and nothing to show, so the
    /// watching starts at once.
    async fn serve_login(
        &self,
        account: Account,
        provider: Arc<dyn AccountProvider>,
        mut login: LoginProcess,
        lines: mpsc::UnboundedReceiver<String>,
        page: Option<String>,
        display: String,
    ) -> Result<LoginStarted, CoreError> {
        let id = account.id.clone();
        let tail = keep_tail(lines);
        let address = page.as_deref().and_then(page_address);
        let deadline = Instant::now() + SERVE_READY_WAIT;
        loop {
            match &address {
                Some(at) if tokio::net::TcpStream::connect(at.as_str()).await.is_ok() => break,
                None => break,
                Some(_) => {}
            }
            if let Ok(Some(exit)) = login.child.try_wait() {
                tokio::time::sleep(Duration::from_millis(200)).await;
                return Err(CoreError::Agent(format!(
                    "`{display}` stopped ({exit}) before serving its login page{}",
                    tail_text(&tail)
                )));
            }
            if Instant::now() >= deadline {
                login.kill();
                return Err(CoreError::Agent(format!(
                    "`{display}` did not serve its login page within {} s{}",
                    SERVE_READY_WAIT.as_secs(),
                    tail_text(&tail)
                )));
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let was_logged_in = self
            .statuses
            .lock()
            .unwrap()
            .get(&id)
            .is_some_and(|(_, status)| status.logged_in);
        let pid = login.child.id();
        self.logins.lock().await.insert(id.clone(), login);
        self.bus
            .publish(EventKind::AccountLoginPending {
                id: id.clone(),
                url: page.clone(),
            })
            .await?;

        let bus = self.bus.clone();
        let logins = self.logins.clone();
        let statuses = self.statuses.clone();
        let shown = display.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let mut seen_logged_out = !was_logged_in;
            let (status, stopped) = loop {
                tokio::time::sleep(SERVE_LOGIN_POLL).await;
                let stopped = {
                    let mut logins = logins.lock().await;
                    let Some(login) = logins.get_mut(&id).filter(|l| l.child.id() == pid) else {
                        return; // replaced or cancelled
                    };
                    let stopped = login.child.try_wait().ok().flatten();
                    if stopped.is_some() {
                        logins.remove(&id);
                    }
                    stopped
                };
                provider.forget_status(&account);
                let status = provider.status(&account).await;
                seen_logged_out |= !status.logged_in;
                let done = status.logged_in && seen_logged_out;
                if done || stopped.is_some() || started.elapsed() >= LOGIN_LIMIT {
                    break (status, stopped);
                }
            };
            {
                let mut logins = logins.lock().await;
                if logins.get(&id).is_some_and(|l| l.child.id() == pid)
                    && let Some(mut login) = logins.remove(&id)
                {
                    login.kill();
                }
            }
            record_status(&statuses, &id, status.clone());
            let ok = status.logged_in;
            let message = (!ok).then(|| match stopped {
                Some(exit) => format!("`{shown}` stopped ({exit}){}", tail_text(&tail)),
                None => format!(
                    "not logged in after {} minutes; the sign-in was stopped",
                    LOGIN_LIMIT.as_secs() / 60
                ),
            });
            let _ = bus
                .publish(EventKind::AccountLoginFinished { id, ok, message })
                .await;
        });
        Ok(LoginStarted {
            url: page,
            command: display,
            manual: None,
        })
    }
}

impl Accounts {
    /// Reads every account's status in the background, so the first page to ask does not
    /// wait for the vendors' CLIs.
    pub fn warm(self: &Arc<Self>) {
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
    pub fn watch(self: &Arc<Self>) {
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

    async fn on_event(&self, event: &Event) {
        match &event.kind {
            EventKind::AccountLoginFinished { id, .. } | EventKind::AccountRemoved { id } => {
                self.model_reads.lock().unwrap().entries.remove(id);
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
                let Ok(provider) = self.provider(name).cloned() else {
                    return;
                };
                let Ok(accounts) = self.store().list_accounts().await else {
                    return;
                };
                for account in accounts.into_iter().filter(|a| a.provider == *name) {
                    self.model_reads.lock().unwrap().entries.remove(&account.id);
                    provider.forget_status(&account);
                    self.refresh_status(account, provider.clone());
                }
            }
            _ => {}
        }
    }
}

/// What an account reads as when it paused before any status was cached: logged out, with
/// the risk reason as the note a person sees.
fn paused_status(reason: String) -> AccountStatus {
    AccountStatus {
        logged_in: false,
        auth_mode: None,
        email: None,
        plan: None,
        subscription_until: None,
        rate_limits: Vec::new(),
        limit_reached: false,
        credits: None,
        limits: Vec::new(),
        reset_credits: Vec::new(),
        source: Some(DataSource::Snapshot),
        as_of: None,
        note: Some(reason),
        login_unknown: false,
    }
}

/// Counts one risk signal and, when it trips, pauses the account and stops its agents. Free
/// of `Accounts` so a spawned status read can call it too.
async fn record_risk_signal(
    bus: &EventBus,
    risk: &RiskRecords,
    id: &str,
    signal: crossagents_orchestrator::risk::Signal,
) -> Option<String> {
    let tripped = {
        let mut risk = risk.lock().unwrap();
        let health = risk.entry(id.to_owned()).or_default();
        crossagents_orchestrator::risk::record(health, Utc::now(), signal)
    };
    if let Some(reason) = &tripped {
        pause_and_stop(bus, risk, id, reason).await;
    }
    tripped
}

/// Pauses the account and stops every agent bound to it. `pause` keeps the first reason; the
/// agents are stopped either way. Store-only, so a background task can call it.
async fn pause_and_stop(bus: &EventBus, risk: &RiskRecords, id: &str, why: &str) {
    {
        let mut risk = risk.lock().unwrap();
        let health = risk.entry(id.to_owned()).or_default();
        health.pause(Utc::now(), why.to_owned());
    }
    let Ok(agents) = bus.store().list_agents().await else {
        return;
    };
    for agent in agents {
        if account_of(&agent).as_deref() != Some(id) || agent.status == AgentStatus::Stopped {
            continue;
        }
        if bus
            .store()
            .update_agent_status(agent.id, AgentStatus::Stopped)
            .await
            .is_ok()
        {
            let _ = bus
                .publish(EventKind::AgentStatusChanged {
                    id: agent.id,
                    from: agent.status,
                    to: AgentStatus::Stopped,
                })
                .await;
        }
    }
}

/// Stores a fresh read of account `id` (see [`keep_last_quota`]). Returns what is now
/// served, whether it differs from what was (apart from when it was read), and the risk
/// signal the change itself carried (a login that fell from `true` to `false`).
fn record_status(
    statuses: &Statuses,
    id: &str,
    fresh: AccountStatus,
) -> (
    AccountStatus,
    bool,
    Option<crossagents_orchestrator::risk::Signal>,
) {
    let mut statuses = statuses.lock().unwrap();
    let previous = statuses.get(id).map(|(_, status)| status.clone());
    // Only a read that could tell is a logout: one that timed out or could not run the CLI
    // says nothing about the login, and taking it for a logout paused healthy accounts.
    let signal = previous
        .as_ref()
        .filter(|_| !fresh.login_unknown)
        .and_then(|old| {
            crossagents_orchestrator::risk::classify_login(old.logged_in, fresh.logged_in)
        });
    let status = keep_last_login(previous.as_ref(), fresh);
    let status = keep_last_quota(previous.as_ref(), status);
    let changed = previous.is_none_or(|old| {
        let undated = |s: &AccountStatus| AccountStatus {
            as_of: None,
            ..s.clone()
        };
        undated(&old) != undated(&status)
    });
    statuses.insert(id.to_owned(), (Instant::now(), status.clone()));
    (status, changed, signal)
}

/// A read that could not tell whether the account is logged in keeps the last read that
/// could, marked as that read's, instead of showing a healthy account as logged out until
/// the next good read. With no earlier read it is taken as it is: logged out, unknown.
fn keep_last_login(previous: Option<&AccountStatus>, fresh: AccountStatus) -> AccountStatus {
    match previous {
        Some(last) if fresh.login_unknown && !last.login_unknown => AccountStatus {
            source: Some(DataSource::Snapshot),
            note: Some(match fresh.note {
                Some(why) => format!("{why}; showing the last read status"),
                None => "the login status could not be read; showing the last read status".into(),
            }),
            ..last.clone()
        },
        _ => fresh,
    }
}

/// A read that comes back logged in but without the quota (the vendor's usage call failed
/// or was refused this time) keeps the quota the last read had, marked as that read's
/// figures, instead of wiping it until the next good read. A logged-out read is taken as
/// it is.
fn keep_last_quota(previous: Option<&AccountStatus>, fresh: AccountStatus) -> AccountStatus {
    let has_quota = |s: &AccountStatus| !s.rate_limits.is_empty() || !s.limits.is_empty();
    match previous {
        Some(last) if fresh.logged_in && !has_quota(&fresh) && has_quota(last) => AccountStatus {
            rate_limits: last.rate_limits.clone(),
            limits: last.limits.clone(),
            limit_reached: last.limit_reached,
            credits: fresh.credits.or_else(|| last.credits.clone()),
            reset_credits: last.reset_credits.clone(),
            plan: fresh.plan.or_else(|| last.plan.clone()),
            source: Some(DataSource::Snapshot),
            as_of: last.as_of,
            note: Some(match fresh.note {
                Some(why) => format!("{why}; showing the last read quota"),
                None => "showing the last read quota".into(),
            }),
            ..fresh
        },
        _ => fresh,
    }
}

fn migrate_map_key<V>(map: &mut HashMap<String, V>, old_id: &str, new_id: &str) {
    if let Some(value) = map.remove(old_id) {
        map.insert(new_id.to_owned(), value);
    }
}

/// Copies the conversations of the agents that ran on `old` (bound to it, or implicitly on the
/// CLI's own directory) into `new_home`, so the CLI finds them when it resumes by session id
/// there. Only the files `provider` names for each session the hub knows (its last native id,
/// from the store): never a whole directory, never a credential. The old directory is only
/// read; nothing in it is written or deleted. Returns how many files and directories were
/// copied.
async fn carry_sessions(
    provider: &dyn AccountProvider,
    old: &Account,
    new_home: &Path,
    agents: &[Agent],
    store: &dyn Store,
) -> usize {
    let mut copied = 0;
    for agent in agents {
        if agent.plugin != old.provider || crate::runtime::is_remote_agent(agent) {
            continue;
        }
        let bound = account_of(agent);
        if bound.as_deref().is_some_and(|id| id != old.id) {
            continue;
        }
        let Ok(Some(session)) = store.last_session_id(agent.id).await else {
            continue;
        };
        for relative in provider.session_files(&old.home, &session) {
            // A path the provider names is inside the account's home, or it is not copied.
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                continue;
            }
            let (from, to) = (old.home.join(&relative), new_home.join(&relative));
            if to.exists() {
                continue;
            }
            match copy_tree(&from, &to) {
                Ok(n) => copied += n,
                Err(err) => tracing::warn!(
                    agent = %agent.name,
                    error = %err,
                    "cannot carry a conversation to the account's new home"
                ),
            }
        }
    }
    copied
}

/// Copies a file, or a directory with what is in it (symlinks are skipped), from `from` to
/// `to`; returns how many files were copied.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok(0);
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        let mut copied = 0;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copied += copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(copied);
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(from, to)?;
    Ok(1)
}

/// A relay's base URL as stored: trimmed, `http(s)://` with a host, no trailing slash.
fn normalized_base_url(raw: &str) -> Result<String, CoreError> {
    let url = raw.trim().trim_end_matches('/');
    let lower = url.to_ascii_lowercase();
    let api = AccountApi {
        base_url: url.to_owned(),
        key_hint: None,
        models: Vec::new(),
    };
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
        || api.host().is_none()
    {
        return Err(CoreError::Conflict(
            "中转地址要写成 http:// 或 https:// 开头的完整地址".into(),
        ));
    }
    Ok(url.to_owned())
}

/// A relay's key: trimmed, not empty, one line.
fn checked_key(raw: &str) -> Result<String, CoreError> {
    let key = raw.trim();
    if key.is_empty() {
        return Err(CoreError::Conflict("密钥不能为空".into()));
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CoreError::Conflict("密钥里不能有空白或换行".into()));
    }
    Ok(key.to_owned())
}

/// A model list as stored: trimmed, no empty names, each once, in the order given.
fn normalized_models(models: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for model in models {
        let model = model.trim();
        if !model.is_empty() && !out.iter().any(|m| m == model) {
            out.push(model.to_owned());
        }
    }
    out
}

/// A new relay account's [`AccountApi`] and the key to store beside it.
fn validated_api(api: &CreateAccountApi) -> Result<(AccountApi, String), CoreError> {
    let key = checked_key(&api.key)?;
    Ok((
        AccountApi {
            base_url: normalized_base_url(&api.base_url)?,
            key_hint: crossagents_core::api_key_hint(&key),
            models: normalized_models(&api.models),
        },
        key,
    ))
}

/// `current`'s relay with `change` applied, and the new key if there is one. A key that is
/// left out (or blank) stays as it is.
fn updated_api(
    current: &Account,
    change: &UpdateAccountApi,
) -> Result<(AccountApi, Option<String>), CoreError> {
    let Some(api) = &current.api else {
        return Err(CoreError::Conflict("该账号不是中转账号".into()));
    };
    let mut api = api.clone();
    if let Some(base_url) = &change.base_url {
        api.base_url = normalized_base_url(base_url)?;
    }
    if let Some(models) = &change.models {
        api.models = normalized_models(models);
    }
    let key = match change.key.as_deref().map(str::trim) {
        Some(key) if !key.is_empty() => Some(checked_key(key)?),
        _ => None,
    };
    if let Some(key) = &key {
        api.key_hint = crossagents_core::api_key_hint(key);
    }
    Ok((api, key))
}

/// `codex` -> `Codex`, `codebuddy` -> `CodeBuddy`.
fn capitalize(word: &str) -> String {
    if word == "codebuddy" {
        return "CodeBuddy".into();
    }
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

pub fn account_of(agent: &Agent) -> Option<String> {
    agent
        .config
        .get("account")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// Whether the traffic has a proxy to go through: an explicit proxy URL, or, when no explicit
/// choice is named (`proxy` is `None`), the system or environment proxy. `"direct"` and an
/// invalid value are not usable.
fn proxy_usable(proxy: Option<&str>, system_proxy: bool) -> bool {
    crossagents_drivers::process::is_explicit_proxy_url(proxy) || (proxy.is_none() && system_proxy)
}

/// The refusal for an account that is set to `proxy_only` (its own `egress`, not the default)
/// and has no usable proxy. `None` for every other account, whatever its proxy: `None`
/// egress and `allow_direct` keep their old behaviour.
fn proxy_only_refusal(account: &Account, usable: bool) -> Option<CoreError> {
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

fn apply_proxy_pairs(env: &mut Vec<(String, String)>, proxy: &str) {
    let pairs = crossagents_drivers::process::explicit_proxy_env(Some(proxy));
    if pairs.is_empty() {
        return;
    }
    env.retain(|(k, _)| {
        !crossagents_drivers::process::is_proxy_env_key(k) && !k.eq_ignore_ascii_case("NO_PROXY")
    });
    env.extend(pairs);
}

fn outside(ours: bool) -> String {
    if ours {
        "(unknown CrossAgents agent)".into()
    } else {
        "outside CrossAgents".into()
    }
}

fn role_name(role: Role) -> String {
    match role {
        Role::Planner => "planner",
        Role::Worker => "worker",
        Role::Reviewer => "reviewer",
    }
    .into()
}

/// The agent behind a vendor session, from the event log.
pub(crate) struct Owner {
    pub(crate) name: String,
    pub(crate) role: Role,
    pub(crate) run: Option<RunId>,
}

async fn session_owners(store: &dyn Store) -> Result<HashMap<String, Owner>, CoreError> {
    let mut agents: HashMap<AgentId, (String, Role)> = HashMap::new();
    let mut runs: HashMap<AgentId, RunId> = HashMap::new();
    let mut sessions: Vec<(String, AgentId, Option<RunId>)> = Vec::new();
    let mut after = 0;
    loop {
        let page = store.events_since(after, 1000).await?;
        let Some(last) = page.last() else { break };
        after = last.seq;
        for event in page {
            match event.kind {
                EventKind::AgentCreated { agent } => {
                    agents.insert(agent.id, (agent.name, agent.role));
                }
                EventKind::RunCreated { run } => {
                    runs.insert(run.planner, run.id);
                }
                EventKind::TaskStatusChanged {
                    run_id,
                    assignee: Some(agent),
                    ..
                } => {
                    runs.insert(agent, run_id);
                }
                EventKind::AgentSessionStarted { id, session_id } => {
                    sessions.push((session_id, id, None));
                }
                _ => {}
            }
        }
    }
    Ok(sessions
        .into_iter()
        .filter_map(|(session_id, agent, _)| {
            let (name, role) = agents.get(&agent)?.clone();
            Some((
                session_id,
                Owner {
                    name,
                    role,
                    run: runs.get(&agent).copied(),
                },
            ))
        })
        .collect())
}

/// The lines a login tool writes to either stream, in arrival order.
fn output_lines(child: &mut tokio::process::Child) -> mpsc::UnboundedReceiver<String> {
    let (lines_tx, lines_rx) = mpsc::unbounded_channel::<String>();
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = lines_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    lines_rx
}

type Tail = Arc<std::sync::Mutex<VecDeque<String>>>;

/// Reads `lines` to the end in the background (so the tool never blocks on a full pipe),
/// keeping the last few for error reports.
fn keep_tail(mut lines: mpsc::UnboundedReceiver<String>) -> Tail {
    let tail = Tail::default();
    let kept = tail.clone();
    tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            let mut kept = kept.lock().unwrap();
            if kept.len() == 5 {
                kept.pop_front();
            }
            kept.push_back(line);
        }
    });
    tail
}

/// `:\n<last lines>`, or nothing when the tool said nothing.
fn tail_text(tail: &Tail) -> String {
    let tail = tail.lock().unwrap();
    if tail.is_empty() {
        String::new()
    } else {
        format!(":\n{}", tail.iter().cloned().collect::<Vec<_>>().join("\n"))
    }
}

/// `host:port` of an `http://` page, to see whether it answers yet.
fn page_address(page: &str) -> Option<String> {
    let rest = page.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    authority.contains(':').then(|| authority.to_owned())
}

/// The first https URL in a line of tool output. Plain http links are local callback
/// servers (e.g. `http://localhost:1455`), not the page to open.
fn find_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let url: String = line[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\x27' | '<' | '>' | ')'))
        .collect();
    Some(url.trim_end_matches(['.', ',', ';']).to_owned())
}

/// On Windows a bare program name does not find `npx.cmd`; search `PATH`.
fn resolve_program(program: &str) -> PathBuf {
    crossagents_drivers::process::resolve_program(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossagents_core::RateWindow;

    fn status(logged_in: bool, used: Option<f64>, note: Option<&str>) -> AccountStatus {
        AccountStatus {
            logged_in,
            auth_mode: None,
            email: None,
            plan: Some("pro".into()),
            subscription_until: None,
            rate_limits: used
                .map(|used_percent| RateWindow {
                    name: "five_hour".into(),
                    used_percent,
                    window_seconds: Some(5 * 3600),
                    resets_at: None,
                    remaining: None,
                    total: None,
                })
                .into_iter()
                .collect(),
            limit_reached: false,
            credits: None,
            limits: Vec::new(),
            reset_credits: Vec::new(),
            source: Some(DataSource::Live),
            as_of: Some(Utc::now()),
            note: note.map(str::to_owned),
            login_unknown: false,
        }
    }

    #[test]
    fn a_read_without_the_quota_keeps_the_last_one() {
        let statuses = Statuses::default();
        let (first, changed, _) =
            record_status(&statuses, "claude", status(true, Some(52.0), None));
        assert!(changed && first.rate_limits.len() == 1);

        // The usage call failed this time: the 52% stays, marked as the earlier read's.
        let (kept, changed, _) = record_status(
            &statuses,
            "claude",
            status(true, None, Some("no plan limits")),
        );
        assert_eq!(kept.rate_limits[0].used_percent, 52.0);
        assert_eq!(kept.source, Some(DataSource::Snapshot));
        assert_eq!(kept.as_of, first.as_of);
        assert!(kept.note.unwrap().contains("last read"));
        assert!(changed);

        // A new good read replaces it; the same figures again change nothing.
        let (newer, _, _) = record_status(&statuses, "claude", status(true, Some(60.0), None));
        assert_eq!(newer.rate_limits[0].used_percent, 60.0);
        let (_, changed, _) = record_status(&statuses, "claude", status(true, Some(60.0), None));
        assert!(!changed);

        // Logged out is believed, and the fall from `true` is a risk signal.
        let (out, _, signal) = record_status(&statuses, "claude", status(false, None, None));
        assert!(!out.logged_in && out.rate_limits.is_empty());
        assert_eq!(signal, Some(crossagents_orchestrator::risk::Signal::Logout));
    }

    /// A read that timed out or could not run the CLI is not a logout: it neither counts as
    /// a risk signal nor shows the account logged out. A read that could tell still does.
    #[test]
    fn a_read_that_cannot_tell_is_not_a_logout() {
        let statuses = Statuses::default();
        record_status(&statuses, "claude", status(true, Some(40.0), None));
        let mut unknown = status(false, None, Some("`agent status` did not answer in 20 s"));
        unknown.login_unknown = true;
        let (shown, _, signal) = record_status(&statuses, "claude", unknown.clone());
        assert_eq!(signal, None);
        assert!(shown.logged_in && !shown.login_unknown, "{shown:?}");
        assert_eq!(shown.rate_limits[0].used_percent, 40.0);
        assert_eq!(shown.source, Some(DataSource::Snapshot));
        assert!(shown.note.unwrap().contains("did not answer"));
        // Again: still no signal, however many times the CLI fails.
        let (_, _, signal) = record_status(&statuses, "claude", unknown);
        assert_eq!(signal, None);
        // The CLI saying it is logged out is a signal, as before.
        let (out, _, signal) = record_status(&statuses, "claude", status(false, None, None));
        assert!(!out.logged_in);
        assert_eq!(signal, Some(crossagents_orchestrator::risk::Signal::Logout));
        // A first read that cannot tell is shown as it is.
        let fresh = Statuses::default();
        let mut first = status(false, None, Some("cannot run claude"));
        first.login_unknown = true;
        let (shown, _, signal) = record_status(&fresh, "claude", first);
        assert!(!shown.logged_in && shown.login_unknown && signal.is_none());
    }

    #[test]
    fn finds_urls_in_tool_output() {
        assert_eq!(
            find_url("Open this link: https://auth.openai.com/oauth/authorize?x=1&y=2 to log in")
                .as_deref(),
            Some("https://auth.openai.com/oauth/authorize?x=1&y=2")
        );
        assert!(find_url("Starting local login server on http://localhost:1455.").is_none());
        assert_eq!(
            find_url("go to https://x.test/a.").as_deref(),
            Some("https://x.test/a")
        );
        assert!(find_url("no link here").is_none());
    }

    /// A login tool found as a `.cmd` runs under `cmd.exe`; stopping it must end what
    /// that started too.
    #[cfg(windows)]
    #[tokio::test]
    async fn stopping_a_login_ends_what_its_wrapper_started() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("fake-login.cmd");
        std::fs::write(
            &tool,
            "@ping -n 60 127.0.0.1 >NUL
",
        )
        .unwrap();
        let mut command = tokio::process::Command::new(&tool);
        command.stdout(Stdio::null()).kill_on_drop(true);
        let (child, tree) = spawn_tree(&mut command).unwrap();
        let mut login = LoginProcess { child, tree };
        let deadline = Instant::now() + Duration::from_secs(10);
        while login.tree.active_processes().unwrap() < 2 {
            assert!(Instant::now() < deadline, "ping never started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        login.kill();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !login.tree.is_empty().unwrap() {
            assert!(
                Instant::now() < deadline,
                "something of the login is still running"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[test]
    fn a_served_login_page_is_reached_at_its_host_and_port() {
        assert_eq!(
            page_address("http://localhost:8322/").as_deref(),
            Some("localhost:8322")
        );
        assert_eq!(
            page_address("http://127.0.0.1:9000/login?x=1").as_deref(),
            Some("127.0.0.1:9000")
        );
        assert!(page_address("https://x.test/").is_none());
        assert!(page_address("http://localhost/").is_none());
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use crossagents_core::{LoginCommand, ModelInfo, SessionUsage};
    use crossagents_store_sqlite::SqliteStore;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// A provider whose login tool prints a page and stops, as `agent login` does once the
    /// page is done. `logged_in` is what its account reports afterwards.
    struct PrintLogin {
        logged_in: bool,
        url: &'static str,
    }

    #[async_trait::async_trait]
    impl AccountProvider for PrintLogin {
        fn name(&self) -> &str {
            "qoder"
        }
        fn default_home(&self) -> Option<PathBuf> {
            None
        }
        async fn status(&self, _account: &Account) -> AccountStatus {
            AccountStatus {
                logged_in: self.logged_in,
                auth_mode: None,
                email: None,
                plan: None,
                subscription_until: None,
                rate_limits: Vec::new(),
                limit_reached: false,
                credits: None,
                limits: Vec::new(),
                reset_credits: Vec::new(),
                source: Some(DataSource::Live),
                as_of: Some(Utc::now()),
                note: None,
                login_unknown: false,
            }
        }
        async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
            if self.url == "models-test" {
                vec![ModelInfo {
                    id: "restored".into(),
                    name: "restored".into(),
                    description: None,
                    context_window: None,
                    credit_multiplier: None,
                    speeds: Vec::new(),
                    efforts: None,
                }]
            } else {
                Vec::new()
            }
        }
        fn login_command(&self, _account: &Account) -> LoginCommand {
            // `echo` on either system: the tool writes the link to stdout and exits.
            let command = if cfg!(windows) {
                vec![
                    "cmd.exe".into(),
                    "/c".into(),
                    format!("echo Open this page: {}", self.url),
                ]
            } else {
                vec![
                    "sh".into(),
                    "-c".into(),
                    format!("echo 'Open this page: {}'", self.url),
                ]
            };
            LoginCommand {
                command,
                env: BTreeMap::new(),
                env_remove: Vec::new(),
                serves: None,
                opens_browser: false,
            }
        }
        fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    async fn wait_for_login(
        events: &mut tokio::sync::broadcast::Receiver<Event>,
    ) -> (Option<String>, Option<bool>) {
        let mut url = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let event = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("the login should finish")
                .expect("the bus should stay up");
            match event.kind {
                EventKind::AccountLoginPending { url: pending, .. } => url = pending,
                EventKind::AccountLoginFinished { ok, message, .. } => {
                    if !ok {
                        eprintln!("login failed: {message:?}");
                    }
                    return (url, Some(ok));
                }
                _ => {}
            }
        }
    }

    /// A provider whose login state can be flipped between reads (and whose status reads are
    /// counted), for the login-risk wiring.
    struct FlipLogin {
        logged_in: Arc<AtomicBool>,
        reads: Arc<AtomicUsize>,
        base: PrintLogin,
    }

    impl FlipLogin {
        fn new(logged_in: bool) -> Self {
            Self {
                logged_in: Arc::new(AtomicBool::new(logged_in)),
                reads: Arc::new(AtomicUsize::new(0)),
                base: PrintLogin { logged_in, url: "" },
            }
        }

        fn set(&self, logged_in: bool) {
            self.logged_in.store(logged_in, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl AccountProvider for FlipLogin {
        fn name(&self) -> &str {
            self.base.name()
        }
        fn default_home(&self) -> Option<PathBuf> {
            self.base.default_home()
        }
        async fn status(&self, account: &Account) -> AccountStatus {
            self.reads.fetch_add(1, Ordering::SeqCst);
            AccountStatus {
                logged_in: self.logged_in.load(Ordering::SeqCst),
                ..self.base.status(account).await
            }
        }
        async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            self.base.sessions(account).await
        }
        async fn models(&self, account: &Account) -> Vec<ModelInfo> {
            self.base.models(account).await
        }
        fn login_command(&self, account: &Account) -> LoginCommand {
            self.base.login_command(account)
        }
        fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
            self.base.agent_env(account)
        }
    }

    async fn wait_for(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "a background status read stalled"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn accounts_with(
        provider: PrintLogin,
    ) -> (Arc<Accounts>, Arc<EventBus>, tempfile::TempDir, Account) {
        accounts_with_any(Arc::new(provider)).await
    }

    async fn accounts_with_any(
        provider: Arc<dyn AccountProvider>,
    ) -> (Arc<Accounts>, Arc<EventBus>, tempfile::TempDir, Account) {
        let provider_name = provider.name().to_owned();
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let bus = Arc::new(EventBus::new(store.clone()));
        let accounts = Arc::new(Accounts::new(
            bus.clone(),
            vec![provider],
            dir.path().join("accounts"),
        ));
        let account = Account {
            api: None,
            egress: None,
            proxy: None,
            id: format!("{provider_name}-work"),
            provider: provider_name.clone(),
            label: "work".into(),
            home: dir
                .path()
                .join("accounts")
                .join(format!("{provider_name}-work")),
            created_at: Utc::now(),
        };
        store.insert_account(&account).await.unwrap();
        (accounts, bus, dir, account)
    }

    #[tokio::test]
    async fn model_refresh_clears_only_the_models_returned_for_the_account() {
        let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "models-test",
        })
        .await;
        let store = bus.store();
        store
            .record_unavailable_model("qoder", &account.id, "restored", "invalid model")
            .await
            .unwrap();
        store
            .record_unavailable_model("qoder", &account.id, "still-missing", "invalid model")
            .await
            .unwrap();
        store
            .record_unavailable_model("qoder", "other", "restored", "invalid model")
            .await
            .unwrap();
        accounts.models(&account.id).await.unwrap();
        assert!(
            store
                .unavailable_model("qoder", &account.id, "restored")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .unavailable_model("qoder", &account.id, "still-missing")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .unavailable_model("qoder", "other", "restored")
                .await
                .unwrap()
                .is_some()
        );
    }

    struct GatedModels {
        name: &'static str,
        home: Option<PathBuf>,
        status_gate: Option<Arc<tokio::sync::Semaphore>>,
        reads: AtomicUsize,
        gate: tokio::sync::Semaphore,
    }

    #[async_trait::async_trait]
    impl AccountProvider for GatedModels {
        fn name(&self) -> &str {
            self.name
        }
        fn default_home(&self) -> Option<PathBuf> {
            self.home.clone()
        }
        async fn status(&self, account: &Account) -> AccountStatus {
            if let Some(gate) = &self.status_gate {
                gate.acquire().await.unwrap().forget();
            }
            PrintLogin {
                logged_in: true,
                url: "",
            }
            .status(account)
            .await
        }
        async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, account: &Account) -> Vec<ModelInfo> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.gate.acquire().await.unwrap().forget();
            let id = account.label.clone();
            vec![ModelInfo {
                id: id.clone(),
                name: id,
                description: None,
                context_window: None,
                credit_multiplier: None,
                speeds: vec![crossagents_core::ModelSpeed {
                    id: "priority".into(),
                    name: "Fast".into(),
                }],
                efforts: Some(vec!["low".into(), "high".into()]),
            }]
        }
        fn login_command(&self, _: &Account) -> LoginCommand {
            panic!("no login in model test")
        }
        fn agent_env(&self, _: &Account) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn offered_models_is_nonblocking_coalesced_and_account_scoped() {
        let provider = Arc::new(GatedModels {
            name: "qoder",
            home: None,
            status_gate: None,
            reads: AtomicUsize::new(0),
            gate: tokio::sync::Semaphore::new(0),
        });
        let (accounts, bus, _dir, mut account) = accounts_with_any(provider.clone()).await;
        let started = Instant::now();
        for _ in 0..10 {
            assert!(
                tokio::time::timeout(Duration::from_secs(1), accounts.offered_models("qoder"))
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        eprintln!("cold nonblocking model reads: {:?}", started.elapsed());
        wait_for(|| provider.reads.load(Ordering::SeqCst) == 1).await;
        // Editing the account must not accept the old in-flight result.
        account.label = "new-account-model".into();
        bus.store().update_account(&account).await.unwrap();
        assert!(accounts.offered_models("qoder").await.is_empty());
        wait_for(|| provider.reads.load(Ordering::SeqCst) == 2).await;
        provider.gate.add_permits(2);
        wait_for(|| {
            accounts
                .model_reads
                .lock()
                .unwrap()
                .entries
                .get(&account.id)
                .is_some_and(|r| !r.loading)
        })
        .await;
        assert_eq!(
            accounts.offered_models("qoder").await,
            ["new-account-model"]
        );
        assert_eq!(
            accounts.offered_model_efforts("qoder").await,
            std::collections::BTreeMap::from([(
                "new-account-model".to_owned(),
                vec!["low".to_owned(), "high".to_owned()]
            )])
        );
        let speeds = accounts.offered_model_speeds("qoder").await;
        assert_eq!(speeds["new-account-model"][0].id, "priority");
        assert_eq!(speeds["new-account-model"][0].name, "Fast");
        assert_eq!(provider.reads.load(Ordering::SeqCst), 2);
        // Plugin install/uninstall/refresh and successful login discard the account list.
        for kind in [
            EventKind::PluginChanged {
                name: "qoder".into(),
            },
            EventKind::AccountLoginFinished {
                id: account.id.clone(),
                ok: true,
                message: None,
            },
        ] {
            let event = bus.publish(kind).await.unwrap();
            accounts.on_event(&event).await;
            assert!(accounts.offered_models("qoder").await.is_empty());
            provider.gate.add_permits(1);
            wait_for(|| {
                accounts
                    .model_reads
                    .lock()
                    .unwrap()
                    .entries
                    .get(&account.id)
                    .is_some_and(|r| !r.loading)
            })
            .await;
            assert_eq!(
                accounts.offered_models("qoder").await,
                ["new-account-model"]
            );
        }
        accounts.remove(&account.id).await.unwrap();
        assert!(accounts.offered_models("qoder").await.is_empty());
        // A different hub owns a different cache, even with the same account id.
        let (other, _, _other_dir, _) = accounts_with_any(provider.clone()).await;
        assert!(other.offered_models("qoder").await.is_empty());
    }

    #[tokio::test]
    async fn a_slow_model_provider_does_not_hold_back_another_provider() {
        let slow = Arc::new(GatedModels {
            name: "slow",
            home: None,
            status_gate: None,
            reads: AtomicUsize::new(0),
            gate: tokio::sync::Semaphore::new(0),
        });
        let (_, bus, dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "models-test",
        })
        .await;
        let mut slow_account = account.clone();
        slow_account.id = "slow-work".into();
        slow_account.provider = "slow".into();
        bus.store().insert_account(&slow_account).await.unwrap();
        let accounts = Accounts::new(
            bus,
            vec![
                slow.clone(),
                Arc::new(PrintLogin {
                    logged_in: true,
                    url: "models-test",
                }),
            ],
            dir.path().to_path_buf(),
        );
        assert!(accounts.offered_models("slow").await.is_empty());
        assert!(accounts.offered_models("qoder").await.is_empty());
        wait_for(|| {
            accounts
                .model_reads
                .lock()
                .unwrap()
                .entries
                .get(&account.id)
                .is_some_and(|r| !r.loading)
        })
        .await;
        assert_eq!(accounts.offered_models("qoder").await, ["restored"]);
        assert!(accounts.offered_models("slow").await.is_empty());
        slow.gate.add_permits(1);
    }

    #[tokio::test]
    async fn a_risk_hit_pauses_the_account_and_stops_its_agents() {
        let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "",
        })
        .await;
        let store = bus.store();
        let agent = Agent {
            id: AgentId::new(),
            name: "worker".into(),
            name_source: Default::default(),
            plugin: "qoder".into(),
            driver: None,
            model: None,
            role: Default::default(),
            home: _dir.path().join("worker"),
            cwd: _dir.path().join("worker"),
            config: serde_json::json!({ "account": account.id }),
            status: AgentStatus::Idle,
            created_at: Utc::now(),
            profile: Default::default(),
            topic: None,
            archived_at: None,
            node: None,
        };
        store.insert_agent(&agent).await.unwrap();
        assert!(accounts.fit(&account.id, None).await.at_risk.is_none());

        // Two risk signals trip the account-level breaker.
        accounts
            .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
            .await;
        let tripped = accounts
            .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Logout)
            .await;
        assert!(tripped.is_some(), "the account-level breaker trips");

        assert!(accounts.is_at_risk(&account.id));
        assert!(accounts.risk_reason(&account.id).is_some());
        // Every way of weighing it says at-risk, so routing cannot pick it.
        let fit = accounts.fit(&account.id, None).await;
        assert!(fit.at_risk.is_some());
        assert!(matches!(fit.health, Health::Exhausted(_)), "{fit:?}");
        assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());

        // Every agent bound to it is stopped.
        let stopped = store
            .get_agent(&crossagents_core::AgentKey::Id(agent.id))
            .await
            .unwrap();
        assert_eq!(stopped.status, AgentStatus::Stopped);

        // No retry: a later signal records nothing and the first reason stands.
        let reason = accounts.risk_reason(&account.id);
        assert!(
            accounts
                .record_risk(
                    &account.id,
                    crossagents_orchestrator::risk::Signal::IdentityCheck,
                )
                .await
                .is_none()
        );
        assert_eq!(accounts.risk_reason(&account.id), reason);

        // Only a person re-arms it (`POST /v1/accounts/{id}/rearm`), and only once.
        assert!(accounts.clear_risk(&account.id).await);
        assert!(accounts.fit(&account.id, None).await.at_risk.is_none());
        assert!(!accounts.clear_risk(&account.id).await);
    }

    /// An agent bound to `account`, as `clone_agent_on` writes it.
    async fn worker_on(
        bus: &Arc<EventBus>,
        dir: &tempfile::TempDir,
        account: &Account,
        status: AgentStatus,
    ) -> Agent {
        let agent = Agent {
            id: AgentId::new(),
            name: "worker".into(),
            name_source: Default::default(),
            plugin: "qoder".into(),
            driver: None,
            model: None,
            role: Default::default(),
            home: dir.path().join("worker"),
            cwd: dir.path().join("worker"),
            config: serde_json::json!({ "account": account.id }),
            status,
            created_at: Utc::now(),
            profile: Default::default(),
            topic: None,
            archived_at: None,
            node: None,
        };
        bus.store().insert_agent(&agent).await.unwrap();
        agent
    }

    fn refused(reason: &str) -> RateLimits {
        RateLimits {
            reached: Some(reason.to_owned()),
            ..Default::default()
        }
    }

    /// The real observe entry: an agent's rate-limit report carrying the vendor's refusal.
    /// A quota refusal is not a risk signal; a human check is, and two of them pause.
    #[tokio::test]
    async fn a_human_check_in_a_rate_limit_report_pauses_through_observe() {
        let (accounts, bus, dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "",
        })
        .await;
        let agent = worker_on(&bus, &dir, &account, AgentStatus::Running).await;

        // "rate limit" / "overloaded" name no human check: nothing pauses, however often.
        for _ in 0..3 {
            accounts
                .observe(agent.id, &refused("rate limit exceeded, try again later"))
                .await;
        }
        assert!(!accounts.is_at_risk(&account.id));

        // One vendor refusal naming a human check is below the two-signal floor.
        accounts
            .observe(agent.id, &refused("Identity verification is required"))
            .await;
        assert!(!accounts.is_at_risk(&account.id));
        // The second pauses the account and stops the agent that reported it.
        accounts
            .observe(agent.id, &refused("Please complete the captcha"))
            .await;
        assert!(accounts.is_at_risk(&account.id));
        assert!(
            accounts
                .risk_reason(&account.id)
                .unwrap()
                .contains("captcha")
        );
        assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
        assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
        assert_eq!(
            bus.store()
                .get_agent(&AgentKey::Id(agent.id))
                .await
                .unwrap()
                .status,
            AgentStatus::Stopped
        );
    }

    /// The real status-refresh path: a login that falls from true to false. It takes two
    /// falls in the window to pause, and each fall is classified where the read is stored.
    #[tokio::test]
    async fn a_login_that_falls_away_pauses_through_a_status_refresh() {
        let provider = Arc::new(FlipLogin::new(true));
        let (accounts, _bus, _dir, account) = accounts_with_any(provider.clone()).await;
        // First read caches "logged in"; there is no previous, so no signal.
        assert!(accounts.status(&account.id).await.unwrap().logged_in);

        // Falls once: one signal, below the floor.
        provider.set(false);
        accounts.refresh_status(account.clone(), provider.clone());
        wait_for(|| !accounts.statuses.lock().unwrap()[&account.id].1.logged_in).await;
        assert!(!accounts.is_at_risk(&account.id));

        // Back up, then falls again: the second signal pauses and excludes it.
        provider.set(true);
        accounts.refresh_status(account.clone(), provider.clone());
        wait_for(|| accounts.statuses.lock().unwrap()[&account.id].1.logged_in).await;
        provider.set(false);
        accounts.refresh_status(account.clone(), provider.clone());
        wait_for(|| accounts.is_at_risk(&account.id)).await;

        assert!(
            accounts
                .risk_reason(&account.id)
                .unwrap()
                .contains("login dropped")
        );
        assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
        assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
    }

    /// After a hit nothing probes or retries the account: fit, weigh, status and further
    /// signals leave the provider untouched, and the pause stays until a person clears it.
    #[tokio::test]
    async fn an_at_risk_account_is_never_probed_or_retried() {
        let provider = Arc::new(FlipLogin::new(true));
        let (accounts, _bus, _dir, account) = accounts_with_any(provider.clone()).await;
        accounts
            .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
            .await;
        accounts
            .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Logout)
            .await;
        assert!(accounts.is_at_risk(&account.id));
        let reads = provider.reads.load(Ordering::SeqCst);

        assert!(accounts.fit(&account.id, None).await.at_risk.is_some());
        assert!(accounts.weigh(&account.id, None).await.at_risk.is_some());
        let status = accounts.status(&account.id).await.unwrap();
        assert!(!status.logged_in && status.note.is_some());
        // Another signal is ignored, not another try.
        assert!(
            accounts
                .record_risk(&account.id, crossagents_orchestrator::risk::Signal::Auth)
                .await
                .is_none()
        );
        assert_eq!(
            provider.reads.load(Ordering::SeqCst),
            reads,
            "a paused account must never be probed again"
        );

        // Only a person re-arms it.
        accounts.clear_risk(&account.id).await;
        assert!(!accounts.is_at_risk(&account.id));
    }

    #[tokio::test]
    async fn health_refreshes_a_refusal_without_a_running_agent() {
        let (accounts, _bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "",
        })
        .await;
        accounts.status(&account.id).await.unwrap();
        accounts.mark_reached(&account.id, "refused");
        {
            let mut statuses = accounts.statuses.lock().unwrap();
            statuses.get_mut(&account.id).unwrap().0 = Instant::now() - STATUS_TTL;
        }
        assert!(matches!(
            accounts.health(&account.id, None).await,
            Health::Exhausted(_)
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if accounts.health(&account.id, None).await == Health::Ok {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background status read should clear the old refusal");
    }

    #[tokio::test]
    async fn health_uses_a_resolved_default_model() {
        let (accounts, _bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url: "",
        })
        .await;
        accounts.status(&account.id).await.unwrap();
        accounts
            .default_models
            .lock()
            .unwrap()
            .insert(account.id.clone(), "claude-sonnet-4".into());
        accounts
            .statuses
            .lock()
            .unwrap()
            .get_mut(&account.id)
            .unwrap()
            .1
            .limits = vec![crossagents_core::LimitGroup {
            id: "sonnet".into(),
            name: Some("Sonnet".into()),
            model: Some("sonnet".into()),
            windows: Vec::new(),
            reached: true,
        }];
        assert!(
            matches!(accounts.health(&account.id, None).await, Health::Exhausted(reason) if reason.contains("sonnet"))
        );
        assert_eq!(
            accounts.health(&account.id, Some("claude-opus-4")).await,
            Health::Ok
        );
    }

    /// `agent login` prints its page on stdout and keeps running; the hub hands the link to
    /// the GUI at once and says how the login ended when the tool stops.
    #[tokio::test]
    async fn a_login_prints_its_page_and_finishes() {
        let url = "https://auth.example.com/login?challenge=abc";
        let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: true,
            url,
        })
        .await;
        let mut events = bus.subscribe();
        let started = accounts.login(&account.id).await.unwrap();
        assert_eq!(started.url.as_deref(), Some(url));
        assert!(started.manual.is_none());
        assert!(started.command.contains("cmd.exe") || started.command.contains("sh"));
        assert_eq!(
            wait_for_login(&mut events).await,
            (Some(url.to_owned()), Some(true))
        );
    }

    /// A tool that opens the browser itself: there is no page for
    /// the hub to show, and the account turning logged in is what ends the wait.
    #[tokio::test]
    async fn a_login_that_opens_the_browser_is_watched_without_a_page() {
        let logged_in = Arc::new(AtomicBool::new(false));
        let provider = BrowserLogin(logged_in.clone());
        let (accounts, bus, _dir, account) = accounts_with_any(Arc::new(provider)).await;
        let mut events = bus.subscribe();
        let started = accounts.login(&account.id).await.unwrap();
        assert!(started.url.is_none(), "nothing to open: the tool did it");
        assert!(started.manual.is_none());
        logged_in.store(true, Ordering::SeqCst);

        let mut saw_pending = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let event = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("the login should finish")
                .expect("the bus should stay up");
            match event.kind {
                EventKind::AccountLoginPending { url, .. } => {
                    assert!(url.is_none());
                    saw_pending = true;
                }
                EventKind::AccountLoginFinished { ok, message, .. } => {
                    assert!(ok, "{message:?}");
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_pending, "the person is told the browser is waiting");
    }

    /// A provider whose login tool stays alive until it is stopped, like a browser login.
    struct BrowserLogin(Arc<AtomicBool>);

    #[async_trait::async_trait]
    impl AccountProvider for BrowserLogin {
        fn name(&self) -> &str {
            "mock-browser"
        }
        fn default_home(&self) -> Option<PathBuf> {
            None
        }
        async fn status(&self, _account: &Account) -> AccountStatus {
            AccountStatus {
                logged_in: self.0.load(Ordering::SeqCst),
                auth_mode: None,
                email: None,
                plan: None,
                subscription_until: None,
                rate_limits: Vec::new(),
                limit_reached: false,
                credits: None,
                limits: Vec::new(),
                reset_credits: Vec::new(),
                source: Some(DataSource::Live),
                as_of: Some(Utc::now()),
                note: None,
                login_unknown: false,
            }
        }
        async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
            Vec::new()
        }
        fn login_command(&self, _account: &Account) -> LoginCommand {
            let command = if cfg!(windows) {
                vec![
                    "cmd.exe".into(),
                    "/c".into(),
                    "ping -n 60 127.0.0.1 >nul".into(),
                ]
            } else {
                vec!["sh".into(), "-c".into(), "sleep 60".into()]
            };
            LoginCommand {
                command,
                env: BTreeMap::new(),
                env_remove: Vec::new(),
                serves: None,
                opens_browser: true,
            }
        }
        fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
            Vec::new()
        }
    }

    /// The same tool that ends logged out ends the login as a failure, with what it said.
    #[tokio::test]
    async fn a_login_that_ends_logged_out_fails() {
        let (accounts, bus, _dir, account) = accounts_with(PrintLogin {
            logged_in: false,
            url: "https://auth.example.com/login?challenge=def",
        })
        .await;
        let mut events = bus.subscribe();
        accounts.login(&account.id).await.unwrap();
        assert_eq!(
            wait_for_login(&mut events).await,
            (
                Some("https://auth.example.com/login?challenge=def".to_owned()),
                Some(false)
            )
        );
    }

    #[tokio::test]
    async fn a_login_clears_cached_logged_out_status_before_checking() {
        struct CachedLogin {
            logged_in: Arc<AtomicBool>,
            cached_logged_in: std::sync::Mutex<Option<bool>>,
            url: &'static str,
        }

        #[async_trait::async_trait]
        impl AccountProvider for CachedLogin {
            fn name(&self) -> &str {
                "cached-cli"
            }
            fn default_home(&self) -> Option<PathBuf> {
                None
            }
            async fn status(&self, _account: &Account) -> AccountStatus {
                let mut cache = self.cached_logged_in.lock().unwrap();
                let value = *cache.get_or_insert_with(|| self.logged_in.load(Ordering::SeqCst));
                AccountStatus {
                    logged_in: value,
                    auth_mode: None,
                    email: None,
                    plan: None,
                    subscription_until: None,
                    rate_limits: Vec::new(),
                    limit_reached: false,
                    credits: None,
                    limits: Vec::new(),
                    reset_credits: Vec::new(),
                    source: Some(DataSource::Live),
                    as_of: Some(Utc::now()),
                    note: None,
                    login_unknown: false,
                }
            }
            async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
                Ok(Vec::new())
            }
            async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
                Vec::new()
            }
            fn login_command(&self, _account: &Account) -> LoginCommand {
                let command = if cfg!(windows) {
                    vec![
                        "cmd.exe".into(),
                        "/c".into(),
                        format!("echo Open this page: {}", self.url),
                    ]
                } else {
                    vec![
                        "sh".into(),
                        "-c".into(),
                        format!("printf '%s\\n' 'Open this page: {}'", self.url),
                    ]
                };
                LoginCommand {
                    command,
                    env: BTreeMap::new(),
                    env_remove: Vec::new(),
                    serves: None,
                    opens_browser: false,
                }
            }
            fn forget_status(&self, _account: &Account) {
                *self.cached_logged_in.lock().unwrap() = None;
            }
            fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
                Vec::new()
            }
        }

        let logged_in = Arc::new(AtomicBool::new(false));
        let url = "https://qoder.com/device/selectAccounts?challenge=xyz";
        let (accounts, bus, _dir, account) = accounts_with_any(Arc::new(CachedLogin {
            logged_in: logged_in.clone(),
            cached_logged_in: std::sync::Mutex::new(None),
            url,
        }))
        .await;
        assert!(!accounts.status(&account.id).await.unwrap().logged_in);
        logged_in.store(true, Ordering::SeqCst);

        let mut events = bus.subscribe();
        accounts.login(&account.id).await.unwrap();
        assert_eq!(
            wait_for_login(&mut events).await,
            (Some(url.to_owned()), Some(true))
        );
    }
}

/// Whether an account has quota left.
#[derive(Debug, Clone, PartialEq)]
pub enum Health {
    /// Nothing known yet (first read still running): treated as usable.
    Unknown,
    Ok,
    /// About to run out: a window at [`LOW_PERCENT`] or more.
    Low(String),
    /// Out: a window at 100%, the vendor says the limit is reached, or no credits left.
    Exhausted(String),
}

impl Health {
    pub fn usable(&self) -> bool {
        matches!(self, Self::Unknown | Self::Ok)
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Low(why) | Self::Exhausted(why) => Some(why),
            _ => None,
        }
    }
}

/// A window this full counts as about to run out.
pub const LOW_PERCENT: f64 = 90.0;

/// How much of a window must be left, when it resets within [`EXPIRING_WITHIN`], for its
/// quota to be worth spending on more work now (magpie-lancer §2.5).
///
/// Half: below that, the quota left is about one turn, not enough to change what the run
/// plans, so a notice would only add noise. The reference example is 60% left.
pub const SPARE_PERCENT: f64 = 50.0;

/// How soon before its reset a window's leftover quota counts as about to be lost.
///
/// Two hours: long enough for a planner to read a notice and dispatch a task, short enough
/// that the notice is actionable. The reference example uses "2 hours".
pub const EXPIRING_WITHIN: chrono::Duration = chrono::Duration::hours(2);

/// What routing weighs an account by: its health, how full its fullest window is, when its
/// quota is replaced, and whether an expiry is about to waste a lot of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    pub health: Health,
    /// Percent used of the fullest window still running.
    pub fullest: Option<f64>,
    /// The name of that window, for saying why.
    pub fullest_window: Option<String>,
    /// When the running window that resets first is replaced (its unused quota is lost).
    pub resets_at: Option<DateTime<Utc>>,
    /// The vendor or an agent refused it since its last good reading: it goes last, but is
    /// still a candidate (magpie-lancer §2.2).
    pub failed: bool,
    /// A window that resets soon with much of it unused.
    pub expiring: Option<Expiring>,
    /// Why the account paused itself on a risk signal, if it did. Such an account is
    /// excluded from routing, not ranked lower (docs/ACCOUNT-RISK.md 「风控熔断」).
    pub at_risk: Option<String>,
}

impl Fit {
    pub(crate) fn unknown() -> Self {
        Self {
            health: Health::Unknown,
            fullest: None,
            fullest_window: None,
            resets_at: None,
            failed: false,
            expiring: None,
            at_risk: None,
        }
    }
}

/// The running window that resets soon with the most unused quota, if any: use it or lose
/// it (magpie-lancer §2.5).
pub(crate) fn expiring_of(windows: &[crossagents_core::RateWindow]) -> Option<Expiring> {
    let now = Utc::now();
    windows
        .iter()
        .filter(|w| {
            w.resets_at
                .is_some_and(|at| at > now && at - now <= EXPIRING_WITHIN)
                && 100.0 - w.used_percent >= SPARE_PERCENT
        })
        // Most left first: that is the quota worth planning for.
        .min_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        .map(|w| Expiring {
            window: w.name.clone(),
            remaining_percent: 100.0 - w.used_percent,
            resets_at: w.resets_at.unwrap(),
        })
}

/// A quota window that resets soon with much of it unused: use it or lose it.
#[derive(Debug, Clone, PartialEq)]
pub struct Expiring {
    pub window: String,
    /// Percent of the window still unused.
    pub remaining_percent: f64,
    pub resets_at: DateTime<Utc>,
}

fn judge(
    windows: &[crossagents_core::RateWindow],
    reached: Option<&str>,
    credits: Option<&crossagents_core::Credits>,
) -> Health {
    if let Some(why) = reached
        && !windows_expired(windows)
    {
        return Health::Exhausted(format!("its limit is reached ({why})"));
    }
    if let Some(credits) = credits
        && !credits.unlimited
        && let Some(balance) = credits
            .balance
            .as_deref()
            .and_then(|b| b.trim().parse::<f64>().ok())
        && balance <= 0.0
    {
        return Health::Exhausted("no credits left".into());
    }
    let fullest = windows
        .iter()
        .filter(|w| w.resets_at.is_none_or(|at| at > Utc::now()))
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
    match fullest {
        Some(w) if w.used_percent >= 100.0 => {
            Health::Exhausted(format!("its {} window is used up", w.name))
        }
        Some(w) if w.used_percent >= LOW_PERCENT => Health::Low(format!(
            "its {} window is {:.0}% used",
            w.name, w.used_percent
        )),
        _ => Health::Ok,
    }
}

fn windows_expired(windows: &[crossagents_core::RateWindow]) -> bool {
    !windows.is_empty()
        && windows
            .iter()
            .all(|w| w.resets_at.is_some_and(|at| at <= Utc::now()))
}

// Claude's usage parser derives reached directly from the 100% windows. Other
// providers may report an independent refusal, so do not infer that it expired
// while any of their windows is still active or has no reset time.
fn reached_for_windows<'a>(
    reached: Option<&'a str>,
    windows: &[crossagents_core::RateWindow],
    provider: &str,
) -> Option<&'a str> {
    if provider == "claude" {
        let mut exhausted = windows
            .iter()
            .filter(|w| w.used_percent >= 100.0)
            .peekable();
        if exhausted.peek().is_some()
            && exhausted.all(|w| w.resets_at.is_some_and(|at| at <= Utc::now()))
        {
            return None;
        }
    }
    reached
}

fn matching_top_group(
    windows: &[crossagents_core::RateWindow],
    groups: &[crossagents_core::LimitGroup],
) -> Option<String> {
    if windows.is_empty() {
        return None;
    }
    let mut matches = groups.iter().filter(|g| g.windows == windows);
    let first = matches.next()?;
    matches.next().is_none().then(|| first.id.clone())
}

fn group_applies(
    group: &crossagents_core::LimitGroup,
    model: Option<&str>,
    provider: &str,
) -> bool {
    if provider == "cursor" && group.model.is_none() {
        // Cursor's pools: "all" and the team-wide "overall" cover every model. Auto draws
        // from its own pool; which pool another model draws from is not known, so a full
        // API / individual / pooled pool does not stop it (a real refusal marks that model).
        return match group.id.as_str() {
            "all" | "overall" => true,
            "auto" => {
                model.is_none_or(|m| matches!(m.to_ascii_lowercase().as_str(), "default" | "auto" | ""))
            }
            _ => false,
        };
    }
    let scoped = group.model.as_deref().or_else(|| {
        (provider == "claude" && group.id != "all").then_some(group.id.as_str())
    });
    let Some(scope) = scoped else {
        return true;
    };
    let Some(model) = model else {
        return true;
    };
    let scope = scope.to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    if matches!(model.as_str(), "default" | "auto" | "") {
        return true;
    }
    if scope == model {
        return true;
    }
    if matches!(scope.as_str(), "opus" | "sonnet" | "haiku" | "fable") {
        return model
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part == scope);
    }
    if provider == "claude" && group.model.is_none() {
        let parts: Vec<_> = model.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        return parts.contains(&scope.as_str());
    }
    false
}

#[cfg(test)]
fn judge_for_model(
    windows: &[crossagents_core::RateWindow],
    groups: &[crossagents_core::LimitGroup],
    model: Option<&str>,
    reached: Option<&str>,
    credits: Option<&crossagents_core::Credits>,
) -> Health {
    let top = matching_top_group(windows, groups);
    judge_for_model_with_top(
        windows,
        groups,
        model,
        reached,
        credits,
        top.as_deref(),
        None,
        "",
    )
}

// The health decision combines independent account and model quota inputs.
#[allow(clippy::too_many_arguments)]
fn judge_for_model_with_top(
    windows: &[crossagents_core::RateWindow],
    groups: &[crossagents_core::LimitGroup],
    model: Option<&str>,
    reached: Option<&str>,
    credits: Option<&crossagents_core::Credits>,
    top_group: Option<&str>,
    refusal: Option<&str>,
    provider: &str,
) -> Health {
    let top = top_group.and_then(|id| groups.iter().find(|g| g.id == id));
    let label = |group: &crossagents_core::LimitGroup| match &group.name {
        Some(name) if name != &group.id => format!("limit group {} ({name})", group.id),
        _ => format!("limit group {}", group.id),
    };
    let tagged = |health: Health, group: &crossagents_core::LimitGroup| match health {
        Health::Exhausted(why) => Health::Exhausted(format!("{}: {why}", label(group))),
        Health::Low(why) => Health::Low(format!("{}: {why}", label(group))),
        other => other,
    };
    if let Some(reason) = refusal {
        let health = Health::Exhausted(format!("its limit is reached ({reason})"));
        return match top {
            Some(group) => tagged(health, group),
            None => health,
        };
    }
    // Credits are account-wide, including when the last update belongs to another model.
    let mut result = judge(&[], None, credits);
    if matches!(result, Health::Exhausted(_)) {
        return result;
    }
    if top.is_none_or(|g| group_applies(g, model, provider)) {
        let health = judge(
            windows,
            reached_for_windows(reached, windows, provider),
            None,
        );
        result = match top {
            Some(group) => tagged(health, group),
            None => health,
        };
        if matches!(result, Health::Exhausted(_)) {
            return result;
        }
    }
    for group in groups.iter().filter(|g| group_applies(g, model, provider)) {
        let health = judge(
            &group.windows,
            reached_for_windows(
                group.reached.then_some("limit reached"),
                &group.windows,
                provider,
            ),
            None,
        );
        match health {
            Health::Exhausted(_) => return tagged(health, group),
            Health::Low(_) if !matches!(result, Health::Low(_)) => result = tagged(health, group),
            _ => {}
        }
    }
    result
}

#[cfg(test)]
mod health_tests {
    use super::*;
    use crossagents_core::{Credits, RateWindow};

    fn window(name: &str, used: f64) -> RateWindow {
        RateWindow {
            name: name.into(),
            used_percent: used,
            window_seconds: None,
            resets_at: None,
            remaining: None,
            total: None,
        }
    }

    fn cursor_group(id: &str, name: Option<&str>, used: f64) -> crossagents_core::LimitGroup {
        crossagents_core::LimitGroup {
            id: id.into(),
            name: name.map(str::to_owned),
            model: None,
            windows: vec![window("primary", used)],
            reached: used >= 100.0,
        }
    }

    #[test]
    fn cursor_api_pool_full_leaves_other_models_usable() {
        let windows = [window("primary", 71.0)];
        let groups = [
            cursor_group("all", None, 71.0),
            cursor_group("auto", Some("Auto"), 65.0),
            cursor_group("api", Some("API"), 100.0),
            cursor_group("pooled", Some("团队共享池"), 94.0),
        ];
        let health = |model| {
            judge_for_model_with_top(
                &windows, &groups, Some(model), None, None, Some("all"), None, "cursor",
            )
        };
        assert!(!matches!(health("grok-4.7-xhigh-fast"), Health::Exhausted(_)));
        assert!(!matches!(health("auto"), Health::Exhausted(_)));
    }

    #[test]
    fn cursor_all_pool_full_blocks_the_account() {
        let windows = [window("primary", 100.0)];
        let groups = [cursor_group("all", None, 100.0), cursor_group("api", Some("API"), 20.0)];
        let health = judge_for_model_with_top(
            &windows, &groups, Some("grok-4.7-xhigh-fast"), Some("limit reached"), None,
            Some("all"), None, "cursor",
        );
        assert!(matches!(health, Health::Exhausted(why) if why.contains("limit group all")));
    }

    #[test]
    fn cursor_auto_pool_full_only_blocks_auto() {
        let windows = [window("primary", 50.0)];
        let groups = [cursor_group("all", None, 50.0), cursor_group("auto", Some("Auto"), 100.0)];
        let health = |model| {
            judge_for_model_with_top(
                &windows, &groups, Some(model), None, None, Some("all"), None, "cursor",
            )
        };
        assert!(matches!(health("auto"), Health::Exhausted(why) if why.contains("limit group auto (Auto)")));
        assert!(!matches!(health("grok-4.7-xhigh-fast"), Health::Exhausted(_)));
    }

    #[test]
    fn expired_window_is_not_exhausted() {
        let mut old = window("primary", 100.0);
        old.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
        assert_eq!(judge(&[old], None, None), Health::Ok);
    }

    #[test]
    fn model_groups_only_affect_the_matching_model() {
        let group = crossagents_core::LimitGroup {
            id: "luna-limit".into(),
            name: None,
            model: Some("luna".into()),
            windows: vec![window("primary", 100.0)],
            reached: false,
        };
        let groups = [group];
        assert_eq!(
            judge_for_model(
                &[window("primary", 0.0)],
                &groups,
                Some("other"),
                None,
                None
            ),
            Health::Ok
        );
        assert!(
            matches!(judge_for_model(&[window("primary", 0.0)], &groups, Some("luna"), None, None), Health::Exhausted(reason) if reason.contains("luna-limit"))
        );
    }

    #[test]
    fn scoped_limits_do_not_block_unrelated_explicit_models() {
        for scope in ["fable", "opus", "sonnet", "haiku"] {
            for scoped_model in [None, Some(scope)] {
                let group = crossagents_core::LimitGroup {
                    id: scope.into(),
                    name: Some(scope.into()),
                    model: scoped_model.map(str::to_owned),
                    windows: vec![window("primary", 100.0)],
                    reached: true,
                };
                for model in ["hy3", "gpt-6"] {
                    assert_eq!(
                        judge_for_model_with_top(
                            &[],
                            std::slice::from_ref(&group),
                            Some(model),
                            None,
                            None,
                            None,
                            None,
                            "claude"
                        ),
                        Health::Ok,
                        "{scope} must not block {model}"
                    );
                }
                assert!(
                    matches!(
                        judge_for_model_with_top(
                            &[],
                            std::slice::from_ref(&group),
                            Some(&format!("claude-{scope}-4")),
                            None,
                            None,
                            None,
                            None,
                            "claude"
                        ),
                        Health::Exhausted(_)
                    ),
                    "matching family must remain exhausted for {scope}"
                );
                assert!(
                    matches!(
                        judge_for_model_with_top(
                            &[],
                            &[group],
                            None,
                            None,
                            None,
                            None,
                            None,
                            "claude"
                        ),
                        Health::Exhausted(_)
                    ),
                    "unresolved default must remain conservative for {scope}"
                );
            }
        }
    }

    #[test]
    fn universal_and_family_limits_are_not_lost() {
        let group = |id: &str, model: Option<&str>| crossagents_core::LimitGroup {
            id: id.into(),
            name: Some(id.into()),
            model: model.map(str::to_owned),
            windows: vec![window("primary", 100.0)],
            reached: false,
        };
        for (g, model) in [
            (group("codex", None), Some("gpt-6")),
            (group("sonnet", Some("sonnet")), Some("claude-sonnet-4-5")),
            (group("fable", None), Some("fable")),
            (group("luna", Some("luna")), None),
        ] {
            assert!(matches!(
                judge_for_model(&[], &[g], model, None, None),
                Health::Exhausted(_)
            ));
        }
    }

    #[test]
    fn group_reached_and_expired_reached() {
        let g = crossagents_core::LimitGroup {
            id: "codex".into(),
            name: Some("Codex".into()),
            model: None,
            windows: vec![window("primary", 4.0)],
            reached: true,
        };
        assert!(
            matches!(judge_for_model(&[], &[g], Some("x"), None, None), Health::Exhausted(reason) if reason.contains("codex") && reason.contains("Codex"))
        );
        let mut expired = window("primary", 100.0);
        expired.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
        assert_eq!(judge(&[expired], Some("rate_limited"), None), Health::Ok);
    }

    #[test]
    fn scoped_groups_and_top_level_ownership() {
        let make = |id: &str, model: Option<&str>, used: f64, reached: bool| {
            crossagents_core::LimitGroup {
                id: id.into(),
                name: Some(format!("{id} plan")),
                model: model.map(str::to_owned),
                windows: vec![window("primary", used)],
                reached,
            }
        };
        let groups = [
            make("luna", Some("gpt-6-luna"), 100.0, true),
            make("other", Some("gpt-6"), 0.0, false),
        ];
        let top = &groups[0].windows;
        assert_eq!(
            judge_for_model_with_top(
                top,
                &groups,
                Some("gpt-6"),
                Some("rate_limited"),
                None,
                Some("luna"),
                None,
                "codex"
            ),
            Health::Ok
        );
        assert!(
            matches!(judge_for_model_with_top(top, &groups, Some("gpt-6-luna"), Some("rate_limited"), None, Some("luna"), None, "codex"), Health::Exhausted(reason) if reason.contains("luna") && reason.contains("luna plan"))
        );
        assert!(matches!(
            judge_for_model_with_top(
                top,
                &groups,
                Some("gpt-6"),
                Some("rate_limited"),
                None,
                Some("luna"),
                Some("refused"),
                "codex"
            ),
            Health::Exhausted(_)
        ));
        for provider in ["claude"] {
            let group = make("fable", None, 100.0, true);
            assert!(matches!(
                judge_for_model_with_top(
                    &[],
                    std::slice::from_ref(&group),
                    Some("claude-fable-4"),
                    None,
                    None,
                    None,
                    None,
                    provider
                ),
                Health::Exhausted(_)
            ));
            assert_eq!(
                judge_for_model_with_top(
                    &[],
                    &[group],
                    Some("claude-sonnet-4"),
                    None,
                    None,
                    None,
                    None,
                    provider
                ),
                Health::Ok
            );
        }
    }

    #[test]
    fn reached_lives_until_all_known_windows_reset() {
        let mut old = window("primary", 100.0);
        old.resets_at = Some(Utc::now() - chrono::Duration::seconds(1));
        let mut group = crossagents_core::LimitGroup {
            id: "codex".into(),
            name: Some("Codex".into()),
            model: None,
            windows: vec![old.clone()],
            reached: true,
        };
        assert_eq!(
            judge_for_model(&[], &[group.clone()], Some("gpt"), None, None),
            Health::Ok
        );
        group.windows.push(window("secondary", 1.0));
        group.id = "all".into();
        assert_eq!(
            judge_for_model_with_top(
                &[],
                &[group.clone()],
                Some("gpt"),
                None,
                None,
                None,
                None,
                "claude"
            ),
            Health::Ok
        );
        assert!(matches!(
            judge_for_model(&[], &[group.clone()], Some("gpt"), None, None),
            Health::Exhausted(_)
        ));
        group.windows[1].used_percent = 100.0;
        assert!(matches!(
            judge_for_model(&[], &[group], Some("gpt"), None, None),
            Health::Exhausted(_)
        ));
        assert!(matches!(
            judge(&[window("primary", 100.0)], Some("reached"), None),
            Health::Exhausted(_)
        ));
    }
    #[test]
    fn judges_windows_limits_and_credits() {
        assert_eq!(judge(&[window("5h", 40.0)], None, None), Health::Ok);
        assert!(
            matches!(judge(&[window("5h", 40.0), window("weekly", 93.0)], None, None), Health::Low(why) if why.contains("weekly"))
        );
        assert!(matches!(
            judge(&[window("5h", 100.0)], None, None),
            Health::Exhausted(_)
        ));
        assert!(matches!(
            judge(&[], Some("rate_limited"), None),
            Health::Exhausted(_)
        ));
        let empty = Credits {
            has_credits: false,
            unlimited: false,
            balance: Some("0".into()),
        };
        assert!(matches!(
            judge(&[], None, Some(&empty)),
            Health::Exhausted(_)
        ));
        let unlimited = Credits {
            unlimited: true,
            ..empty
        };
        assert_eq!(judge(&[], None, Some(&unlimited)), Health::Ok);
    }
}

#[cfg(test)]
mod egress_tests {
    use super::*;
    use crossagents_store_sqlite::SqliteStore;

    fn observed(ip: Option<&str>, country: Option<&str>) -> crossagents_core::EgressRecord {
        crossagents_core::EgressRecord {
            account: "test".into(),
            egress_ip: ip.map(str::to_owned),
            asn: ip.map(|_| "AS1".to_owned()),
            country: country.map(str::to_owned),
            at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn new_ip_notifies_without_blocking() {
        let accounts = accounts(None, &[], &[]).await;
        accounts
            .apply_fingerprint(AgentId::new(), observed(Some("192.0.2.1"), Some("US")))
            .await
            .unwrap();
        let items = accounts.store().list_human_items(false).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, crossagents_core::HumanItemKind::Notice);
        assert_eq!(
            accounts
                .store()
                .list_egress_records("test")
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn changed_country_waits_for_explicit_confirmation() {
        let accounts = accounts(None, &[], &[]).await;
        let agent = AgentId::new();
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
            .await
            .unwrap();
        assert!(
            accounts
                .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
                .await
                .is_err()
        );
        // What the person sees on the card: held, and why. The hub says it, not the notice.
        let block = accounts
            .egress_block("test")
            .expect("the block is recorded");
        assert!(block.contains("US"), "{block}");
        assert!(block.contains("GB"), "{block}");
        let mut question = accounts
            .store()
            .list_human_items(false)
            .await
            .unwrap()
            .into_iter()
            .find(|i| i.kind == crossagents_core::HumanItemKind::Question)
            .unwrap();
        question.status = crossagents_core::HumanItemStatus::Answered;
        question.answer = Some("允许".into());
        accounts.store().put_human_item(&question).await.unwrap();
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
            .await
            .unwrap();
        // Approved: the next start goes through, so the card stops saying it is held.
        assert_eq!(accounts.egress_block("test"), None);
        assert_eq!(
            accounts
                .store()
                .list_egress_records("test")
                .await
                .unwrap()
                .last()
                .unwrap()
                .country
                .as_deref(),
            Some("GB")
        );
    }

    #[tokio::test]
    async fn unavailable_fingerprint_does_not_block() {
        let accounts = accounts(None, &[], &[]).await;
        accounts
            .apply_fingerprint(AgentId::new(), observed(None, None))
            .await
            .unwrap();
        assert!(
            accounts
                .store()
                .list_human_items(false)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            super::egress::lookup_fingerprint("http://example.invalid", "http://127.0.0.1:1")
                .await,
            None
        );
    }

    #[tokio::test]
    async fn unavailable_fingerprint_preserves_last_known_observation() {
        let accounts = accounts(None, &[], &[]).await;
        let agent = AgentId::new();
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
            .await
            .unwrap();
        accounts
            .apply_fingerprint(agent, observed(None, None))
            .await
            .unwrap();

        let fingerprint = accounts.fingerprint("test").await.unwrap();
        assert_eq!(fingerprint.ip.as_deref(), Some("192.0.2.1"));
        assert_eq!(fingerprint.country.as_deref(), Some("US"));
        assert_eq!(
            accounts
                .store()
                .list_egress_records("test")
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn missing_asn_does_not_turn_a_country_lookup_into_a_block_or_baseline() {
        let accounts = accounts(None, &[], &[]).await;
        let agent = AgentId::new();
        accounts
            .apply_fingerprint(agent, observed(Some("192.0.2.1"), Some("US")))
            .await
            .unwrap();
        let mut incomplete = observed(Some("192.0.2.2"), Some("GB"));
        incomplete.asn = None;
        accounts.apply_fingerprint(agent, incomplete).await.unwrap();
        assert!(
            accounts
                .apply_fingerprint(agent, observed(Some("192.0.2.2"), Some("GB")))
                .await
                .is_err()
        );
    }

    fn account(provider: &str, id: &str, egress: Option<EgressPolicy>) -> Account {
        Account {
            api: None,
            egress,
            proxy: None,
            id: id.into(),
            provider: provider.into(),
            label: String::new(),
            home: PathBuf::from("/accounts").join(id),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn a_proxy_only_account_with_no_usable_proxy_is_refused_in_chinese_without_an_address() {
        let mut pinned = account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
        pinned.label = "工作账号".into();
        let err = proxy_only_refusal(&pinned, false).expect("refused");
        let CoreError::Conflict(message) = err else {
            panic!("expected a conflict");
        };
        assert!(message.contains("工作账号"), "{message}");
        assert!(message.contains("只走代理"), "{message}");
        assert!(message.contains("允许直连"), "{message}");
        assert!(!message.contains("127.0.0.1"), "{message}");
    }

    #[test]
    fn a_proxy_only_account_with_a_usable_proxy_is_not_refused() {
        let pinned = account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
        assert!(proxy_only_refusal(&pinned, true).is_none());
    }

    #[test]
    fn an_account_without_its_own_proxy_only_setting_keeps_the_direct_fallback() {
        // Unset (None, i.e. the provider default) and allow_direct: no refusal, as before.
        for egress in [None, Some(EgressPolicy::AllowDirect)] {
            let plain = account("claude", "claude-plain", egress);
            assert!(proxy_only_refusal(&plain, false).is_none(), "{egress:?}");
        }
    }

    #[test]
    fn only_an_explicit_proxy_url_or_the_system_proxy_is_usable() {
        assert!(proxy_usable(Some("http://127.0.0.1:1"), false));
        assert!(proxy_usable(Some("socks5://127.0.0.1:1"), false));
        assert!(!proxy_usable(Some("direct"), true), "direct is not a proxy");
        assert!(!proxy_usable(Some("not a proxy"), true), "invalid is not a proxy");
        assert!(proxy_usable(None, true), "no explicit choice follows the system proxy");
        assert!(!proxy_usable(None, false), "nothing to follow");
    }

    #[tokio::test]
    async fn a_proxy_only_account_is_refused_before_any_probe_without_a_proxy() {
        let accounts = accounts(None, &[], &[]).await;
        let mut pinned = account("claude", "claude-work", Some(EgressPolicy::ProxyOnly));
        pinned.proxy = None;
        // The account's own proxy is `direct`: explicitly no proxy, so refused.
        let mut direct = pinned.clone();
        direct.proxy = Some("direct".into());
        let err = accounts
            .ensure_usable_proxy(&direct, None)
            .expect_err("direct is refused for proxy_only");
        assert!(err.to_string().contains("claude-work"), "{err}");
        // An agent's own proxy override names a usable proxy, so the account passes.
        assert!(accounts
            .ensure_usable_proxy(&direct, Some("http://127.0.0.1:1"))
            .is_ok());
    }

    async fn accounts(
        default: Option<EgressPolicy>,
        by_provider: &[(&str, EgressPolicy)],
        by_account: &[(&str, EgressPolicy)],
    ) -> Accounts {
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let bus = Arc::new(EventBus::new(store));
        let map = |pairs: &[(&str, EgressPolicy)]| {
            pairs
                .iter()
                .map(|(key, policy)| ((*key).to_owned(), *policy))
                .collect()
        };
        Accounts::new(bus, Vec::new(), PathBuf::from("/accounts")).with_egress(
            default,
            map(by_provider),
            map(by_account),
        )
    }

    #[tokio::test]
    async fn the_account_then_the_config_then_the_provider_decides() {
        // No override: the provider default, and the account's own choice when it has one.
        let plain = accounts(None, &[], &[]).await;
        assert_eq!(
            plain.egress_for(&account("claude", "claude-work", None)),
            EgressPolicy::ProxyOnly
        );
        assert_eq!(
            plain.egress_for(&account("qoder", "buddy", None)),
            EgressPolicy::AllowDirect
        );
        assert_eq!(
            plain.egress_for(&account(
                "claude",
                "claude-work",
                Some(EgressPolicy::AllowDirect)
            )),
            EgressPolicy::AllowDirect
        );
        // The finer key wins: the per-account override beats everything, and a provider
        // table does not overturn an account's explicit choice.
        let overridden = accounts(
            Some(EgressPolicy::ProxyOnly),
            &[("claude", EgressPolicy::AllowDirect)],
            &[("claude-work", EgressPolicy::ProxyOnly)],
        )
        .await;
        assert_eq!(
            overridden.egress_for(&account("claude", "claude-work", None)),
            EgressPolicy::ProxyOnly
        );
        assert_eq!(
            overridden.egress_for(&account(
                "claude",
                "claude-other",
                Some(EgressPolicy::ProxyOnly)
            )),
            EgressPolicy::ProxyOnly
        );
        assert_eq!(
            overridden.egress_for(&account("claude", "claude-third", None)),
            EgressPolicy::AllowDirect
        );
        assert_eq!(
            overridden.egress_for(&account("qoder", "buddy", None)),
            EgressPolicy::ProxyOnly
        );
        // The variable an agent gets carries the resolved value, not the raw field.
        assert_eq!(
            overridden
                .egress_for(&account("qoder", "buddy", None))
                .as_str(),
            "proxy_only"
        );
    }
}

/// CrossAgents owns every account: nothing of a CLI's own directory or the person's shell
/// reaches an agent, and relay accounts hold their key on this machine only.
#[cfg(test)]
mod owned_accounts_tests {
    use super::*;
    use crossagents_core::{LoginCommand, ModelInfo, SessionUsage};
    use crossagents_store_sqlite::SqliteStore;

    /// A provider whose "login" is a marker file in the account's home, and whose own CLI
    /// directory (the person's `~/.codex`) is `own`. `multi` is false for a machine-login
    /// vendor. A conversation is `sessions/<id>.jsonl`.
    struct Fake {
        name: &'static str,
        own: Option<PathBuf>,
        multi: bool,
    }

    impl Fake {
        fn new(name: &'static str, own: Option<PathBuf>) -> Self {
            Self { name, own, multi: true }
        }

        fn machine_login(name: &'static str, own: PathBuf) -> Self {
            Self { name, own: Some(own), multi: false }
        }
    }

    #[async_trait::async_trait]
    impl AccountProvider for Fake {
        fn name(&self) -> &str {
            self.name
        }
        fn default_home(&self) -> Option<PathBuf> {
            self.own.clone()
        }
        fn multi_account(&self) -> bool {
            self.multi
        }
        fn session_files(&self, home: &Path, session_id: &str) -> Vec<PathBuf> {
            let file = PathBuf::from("sessions").join(format!("{session_id}.jsonl"));
            home.join(&file).is_file().then_some(file).into_iter().collect()
        }
        async fn status(&self, account: &Account) -> AccountStatus {
            paused_status(String::new()).with_login(account.home.join("login").exists())
        }
        async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
            Ok(Vec::new())
        }
        async fn models(&self, _: &Account) -> Vec<ModelInfo> {
            Vec::new()
        }
        fn login_command(&self, _: &Account) -> LoginCommand {
            LoginCommand {
                command: vec!["true".into()],
                env: BTreeMap::new(),
                env_remove: Vec::new(),
                serves: None,
                opens_browser: false,
            }
        }
        fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
            vec![("OWN_HOME".into(), account.home.display().to_string())]
        }
    }

    trait WithLogin {
        fn with_login(self, logged_in: bool) -> Self;
    }
    impl WithLogin for AccountStatus {
        fn with_login(mut self, logged_in: bool) -> Self {
            self.logged_in = logged_in;
            self.note = None;
            self
        }
    }

    fn account(id: &str, provider: &str, home: PathBuf) -> Account {
        Account {
            api: None,
            egress: None,
            proxy: None,
            id: id.into(),
            provider: provider.into(),
            label: format!("label of {id}"),
            home,
            created_at: Utc::now(),
        }
    }

    fn agent(plugin: &str, config: serde_json::Value) -> Agent {
        let id = AgentId::new();
        Agent {
            id,
            name: format!("worker-{id}"),
            name_source: Default::default(),
            plugin: plugin.into(),
            driver: None,
            model: None,
            role: Default::default(),
            home: PathBuf::from("/w"),
            cwd: PathBuf::from("/w"),
            config,
            status: AgentStatus::Stopped,
            created_at: Utc::now(),
            profile: Default::default(),
            topic: None,
            archived_at: None,
            node: None,
        }
    }

    async fn hub(
        providers: Vec<Arc<dyn AccountProvider>>,
        root: PathBuf,
    ) -> (Arc<Accounts>, Arc<EventBus>) {
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let bus = Arc::new(EventBus::new(store));
        (Arc::new(Accounts::new(bus.clone(), providers, root)), bus)
    }

    async fn session_started(bus: &EventBus, agent: &Agent, session: &str) {
        bus.publish(EventKind::AgentSessionStarted {
            id: agent.id,
            session_id: session.to_owned(),
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn an_account_on_a_cli_directory_moves_off_it_with_its_conversations_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("home").join(".codex");
        std::fs::create_dir_all(own.join("sessions")).unwrap();
        std::fs::write(own.join("login"), "the person's own login").unwrap();
        std::fs::write(own.join("keep.txt"), "theirs").unwrap();
        for id in ["s-bound", "s-implicit", "s-elsewhere", "s-unknown"] {
            std::fs::write(own.join("sessions").join(format!("{id}.jsonl")), id).unwrap();
        }
        let root = dir.path().join("data").join("accounts");
        let (accounts, bus) = hub(
            vec![Arc::new(Fake::new("codex", Some(own.clone())))],
            root.clone(),
        )
        .await;
        let store = bus.store();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("sessions")).unwrap();
        store.insert_account(&account("codex-default", "codex", own.clone())).await.unwrap();
        store.insert_account(&account("codex-other", "codex", elsewhere.clone())).await.unwrap();
        // The agents that ran on the account: bound to it, and with none (implicitly on the
        // CLI's own directory). One on another account keeps its own, and one is remote.
        let bound = agent("codex", serde_json::json!({ "account": "codex-default" }));
        let implicit = agent("codex", serde_json::json!({}));
        let other = agent("codex", serde_json::json!({ "account": "codex-other" }));
        for (agent, session) in [(&bound, "s-bound"), (&implicit, "s-implicit"), (&other, "s-elsewhere")] {
            store.insert_agent(agent).await.unwrap();
            session_started(&bus, agent, session).await;
        }
        // The new home name is taken by something already: another one is chosen.
        std::fs::create_dir_all(root.join("codex-default")).unwrap();
        std::fs::write(root.join("codex-default").join("other"), "x").unwrap();
        let mut events = bus.subscribe();

        accounts.migrate_stored().await.unwrap();

        let moved = store.get_account("codex-default").await.unwrap();
        assert_eq!(moved.label, "label of codex-default");
        assert_eq!(moved.home, root.join("codex-default-2"));
        assert_eq!(store.get_account("codex-other").await.unwrap().home, elsewhere);
        // It reads as not logged in now.
        assert!(!accounts.status("codex-default").await.unwrap().logged_in);
        // The conversations of the agents that ran on it came along, and only those.
        let copied: Vec<String> = std::fs::read_dir(moved.home.join("sessions"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let mut copied = copied;
        copied.sort();
        assert_eq!(copied, ["s-bound.jsonl", "s-implicit.jsonl"]);
        assert_eq!(
            std::fs::read_to_string(moved.home.join("sessions/s-bound.jsonl")).unwrap(),
            "s-bound"
        );
        assert!(!moved.home.join("login").exists() && !moved.home.join("keep.txt").exists());
        // The person's own directory was only read: everything is where it was.
        assert_eq!(std::fs::read_to_string(own.join("login")).unwrap(), "the person's own login");
        assert_eq!(std::fs::read_to_string(own.join("keep.txt")).unwrap(), "theirs");
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 3);
        assert_eq!(std::fs::read_dir(own.join("sessions")).unwrap().count(), 4);
        let mut updated = 0;
        while let Ok(event) = events.try_recv() {
            if matches!(event.kind, EventKind::AccountUpdated { id } if id == "codex-default") {
                updated += 1;
            }
        }
        assert_eq!(updated, 1);

        // Done once: another start finds nothing to do.
        accounts.migrate_stored().await.unwrap();
        assert_eq!(store.get_account("codex-default").await.unwrap().home, moved.home);
    }

    #[tokio::test]
    async fn a_machine_login_vendor_has_one_account_and_refuses_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let machine = dir.path().join("home").join(".cursor");
        std::fs::create_dir_all(&machine).unwrap();
        std::fs::write(machine.join("login"), "").unwrap();
        let signed_out = dir.path().join("home").join(".codex");
        std::fs::create_dir_all(&signed_out).unwrap();
        std::fs::write(signed_out.join("login"), "").unwrap();
        let (accounts, bus) = hub(
            vec![
                Arc::new(Fake::machine_login("cursor", machine.clone())),
                Arc::new(Fake::new("codex", Some(signed_out.clone()))),
            ],
            dir.path().join("accounts"),
        )
        .await;
        let store = bus.store();
        assert!(!accounts.multi_account("cursor"));
        assert!(accounts.multi_account("codex"));
        assert!(!accounts.multi_account("mock"));

        // The machine login is registered the way it always was, with its own label; a login
        // in Codex's own directory is not.
        accounts.detect_defaults().await.unwrap();
        let listed = store.list_accounts().await.unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].provider, "cursor");
        assert_eq!(listed[0].label, MACHINE_LOGIN_LABEL);
        assert_eq!(listed[0].home, machine);

        // A second account is refused, however it is asked for.
        for home in [None, Some(dir.path().join("second").display().to_string())] {
            let refused = accounts
                .create(CreateAccountRequest {
                    id: "cursor-work".into(),
                    provider: "cursor".into(),
                    label: None,
                    home,
                    api: None,
                })
                .await
                .unwrap_err()
                .to_string();
            assert!(refused.contains("Cursor 只能用本机登录，不支持多账号"), "{refused}");
        }
        assert!(store.get_account("cursor-work").await.is_err());
        assert!(!dir.path().join("second").exists());

        // Extras an older version stored are forgotten at startup (their files stay), and the
        // agents bound to one run on the machine login.
        let extra_home = dir.path().join("extra");
        std::fs::create_dir_all(&extra_home).unwrap();
        store.insert_account(&account("cursor-extra", "cursor", extra_home.clone())).await.unwrap();
        let bound = agent("cursor", serde_json::json!({ "account": "cursor-extra" }));
        store.insert_agent(&bound).await.unwrap();
        accounts.migrate_stored().await.unwrap();
        let ids: Vec<String> = store.list_accounts().await.unwrap().into_iter().map(|a| a.id).collect();
        assert_eq!(ids, ["cursor"]);
        assert!(extra_home.is_dir());
        assert_eq!(accounts.account_for(&bound).await.as_deref(), Some("cursor"));
        let env = accounts.agent_env(&bound).await.unwrap();
        assert!(env.contains(&("OWN_HOME".into(), machine.display().to_string())), "{env:?}");
        // The machine login itself is never moved.
        assert_eq!(store.get_account("cursor").await.unwrap().home, machine);

        // With no account registered yet the first one is the machine login, nothing else; and
        // an agent runs without one, as it always did.
        store.delete_account("cursor").await.unwrap();
        assert!(accounts.agent_env(&agent("cursor", serde_json::json!({}))).await.is_ok());
        let first = accounts
            .create(CreateAccountRequest {
                id: "cursor".into(),
                provider: "cursor".into(),
                label: None,
                home: None,
                api: None,
            })
            .await
            .unwrap();
        assert_eq!(first.home, machine);
        assert_eq!(first.label, MACHINE_LOGIN_LABEL);
    }

    #[tokio::test]
    async fn an_agent_without_an_account_runs_on_the_preferred_one_and_refuses_with_none() {
        let dir = tempfile::tempdir().unwrap();
        let (accounts, bus) = hub(
            vec![Arc::new(Fake::new("codex", None))],
            dir.path().join("accounts"),
        )
        .await;
        let store = bus.store();
        let plain = agent("codex", serde_json::json!({}));

        // None yet: it refuses, and says what to do. A plugin without accounts is unaffected.
        let refusal = accounts.agent_env(&plain).await.unwrap_err().to_string();
        assert!(refusal.contains("先在 设置 → 账号 里登录一个 Codex 账号"), "{refusal}");
        assert!(accounts.agent_env(&agent("mock", serde_json::json!({}))).await.is_ok());

        let signed_out = dir.path().join("a");
        let signed_in = dir.path().join("b");
        std::fs::create_dir_all(&signed_in).unwrap();
        std::fs::write(signed_in.join("login"), "").unwrap();
        store.insert_account(&account("codex-a", "codex", signed_out.clone())).await.unwrap();
        store.insert_account(&account("codex-b", "codex", signed_in.clone())).await.unwrap();

        // Logged-in ones first, though it is not the first account.
        assert_eq!(accounts.account_for(&plain).await.as_deref(), Some("codex-b"));
        let env = accounts.agent_env(&plain).await.unwrap();
        assert!(env.contains(&("OWN_HOME".into(), signed_in.display().to_string())), "{env:?}");
        // One it names is the one it gets.
        let named = agent("codex", serde_json::json!({ "account": "codex-a" }));
        let env = accounts.agent_env(&named).await.unwrap();
        assert!(env.contains(&("OWN_HOME".into(), signed_out.display().to_string())), "{env:?}");
    }

    #[tokio::test]
    async fn a_relay_account_is_created_updated_and_removed_with_its_key_kept_on_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("accounts");
        let (accounts, bus) = hub(
            vec![
                Arc::new(crossagents_plugins::claude_account::ClaudeAccounts::default()),
                Arc::new(crossagents_plugins::codex_account::CodexAccounts::default()),
                Arc::new(Fake::new("qoder", None)),
            ],
            root.clone(),
        )
        .await;
        let key = "sk-relay-test-0123456789abcdef";
        let relay = |id: &str, provider: &str| CreateAccountRequest {
            id: id.into(),
            provider: provider.into(),
            label: None,
            home: None,
            api: Some(CreateAccountApi {
                base_url: " https://relay.example.com/anthropic/ ".into(),
                key: key.into(),
                models: vec![" m1 ".into(), "m2".into(), "m1".into(), String::new()],
            }),
        };

        let created = accounts.create(relay("claude-relay", "claude")).await.unwrap();
        let api = created.api.clone().unwrap();
        assert_eq!(api.base_url, "https://relay.example.com/anthropic");
        assert_eq!(api.key_hint.as_deref(), Some("cdef"));
        assert_eq!(api.models, ["m1", "m2"]);
        assert_eq!(created.home, root.join("claude-relay"));
        // The key is in a private file in the account's home, and nowhere the API shows.
        assert_eq!(crossagents_core::read_api_key(&created.home).as_deref(), Some(key));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(created.home.join(crossagents_core::API_KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let shown = serde_json::to_string(&created).unwrap();
        assert!(!shown.contains(key) && !shown.contains("0123456789"), "{shown}");
        let mut stored = String::new();
        for event in bus.store().events_since(0, 100).await.unwrap() {
            stored.push_str(&serde_json::to_string(&event).unwrap());
        }
        assert!(stored.contains("claude-relay") && !stored.contains(key), "{stored}");

        // Logged in means the key is set; it says there is no plan or quota.
        let status = accounts.status("claude-relay").await.unwrap();
        assert!(status.logged_in);
        assert!(status.plan.is_none() && status.rate_limits.is_empty());
        assert!(status.note.unwrap().contains("没有套餐和额度"));
        // The model list is what agents on it are offered.
        let models: Vec<String> = accounts
            .models("claude-relay")
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(models, ["m1", "m2"]);
        // An agent on it gets the relay in its environment, the key included.
        let on_relay = agent("claude", serde_json::json!({ "account": "claude-relay" }));
        let env = accounts.agent_env(&on_relay).await.unwrap();
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("ANTHROPIC_BASE_URL"), Some("https://relay.example.com/anthropic"));
        assert_eq!(get("ANTHROPIC_AUTH_TOKEN"), Some(key));
        assert_eq!(get("CLAUDE_CONFIG_DIR"), Some(created.home.display().to_string().as_str()));
        // A relay has no login to start.
        let err = accounts.login("claude-relay").await.unwrap_err().to_string();
        assert!(err.contains("中转账号不用登录"), "{err}");
        // Codex: the same, with its own variables.
        let codex = accounts.create(relay("codex-relay", "codex")).await.unwrap();
        let env = accounts
            .agent_env(&agent("codex", serde_json::json!({ "account": "codex-relay" })))
            .await
            .unwrap();
        assert!(env.iter().any(|(k, v)| k == crossagents_core::RELAY_KEY_ENV && v == key));
        assert!(env.iter().any(|(k, _)| k == crossagents_core::RELAY_BASE_URL_ENV));
        assert!(!serde_json::to_string(&codex).unwrap().contains(key));

        // Only Claude and Codex have relays, and the address has to be one.
        assert!(accounts.create(relay("qoder-relay", "qoder")).await.is_err());
        let mut bad = relay("bad-url", "claude");
        bad.api.as_mut().unwrap().base_url = "relay.example.com".into();
        assert!(accounts.create(bad).await.is_err());
        let mut keyless = relay("no-key", "claude");
        keyless.api.as_mut().unwrap().key = "  ".into();
        assert!(accounts.create(keyless).await.is_err());
        assert!(bus.store().get_account("no-key").await.is_err());
        // The CLI's own directory is never an account's home.
        let own = dir.path().join("own");
        std::fs::create_dir_all(&own).unwrap();
        let (guarded, _) = hub(
            vec![Arc::new(Fake::new("codex", Some(own.clone())))],
            dir.path().join("other-root"),
        )
        .await;
        let refused = guarded
            .create(CreateAccountRequest {
                id: "on-own".into(),
                provider: "codex".into(),
                label: None,
                home: Some(own.display().to_string()),
                api: None,
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("不能把"), "{refused}");

        // A key left out stays; a new one replaces it, and its hint follows.
        let updated = accounts
            .update(
                "claude-relay",
                UpdateAccountRequest {
                    label: Some("Relay".into()),
                    api: Some(UpdateAccountApi {
                        base_url: Some("https://other.example.com".into()),
                        key: None,
                        models: Some(vec!["m3".into()]),
                    }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.api.as_ref().unwrap().base_url, "https://other.example.com");
        assert_eq!(updated.api.as_ref().unwrap().models, ["m3"]);
        assert_eq!(updated.api.as_ref().unwrap().key_hint.as_deref(), Some("cdef"));
        assert_eq!(crossagents_core::read_api_key(&updated.home).as_deref(), Some(key));
        let new_key = "sk-relay-new-key-9876543210";
        let updated = accounts
            .update(
                "claude-relay",
                UpdateAccountRequest {
                    api: Some(UpdateAccountApi { key: Some(new_key.into()), ..Default::default() }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.api.as_ref().unwrap().key_hint.as_deref(), Some("3210"));
        assert_eq!(crossagents_core::read_api_key(&updated.home).as_deref(), Some(new_key));
        assert!(!serde_json::to_string(&updated).unwrap().contains(new_key));
        // A login account has no relay to edit.
        accounts
            .create(CreateAccountRequest {
                id: "claude-login".into(),
                provider: "claude".into(),
                label: None,
                home: None,
                api: None,
            })
            .await
            .unwrap();
        let err = accounts
            .update(
                "claude-login",
                UpdateAccountRequest {
                    api: Some(UpdateAccountApi { key: Some(new_key.into()), ..Default::default() }),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("不是中转账号"), "{err}");

        // Renaming the account takes its key along; removing it removes the key.
        let renamed = accounts
            .update(
                "claude-relay",
                UpdateAccountRequest { id: Some("claude-relay-2".into()), ..Default::default() },
            )
            .await
            .unwrap();
        assert_eq!(renamed.home, root.join("claude-relay-2"));
        assert_eq!(crossagents_core::read_api_key(&renamed.home).as_deref(), Some(new_key));
        accounts.remove("claude-relay-2").await.unwrap();
        assert_eq!(crossagents_core::read_api_key(&renamed.home), None);
    }
}
