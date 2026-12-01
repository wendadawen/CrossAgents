use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crossagents_core::{
    Account, AccountProvider, Agent, CoreError, EGRESS_ENV, EgressPolicy, EventBus, EventKind,
    ModelInfo, ModelSpeed,
};

use super::{
    Accounts, DiscoveryEventState, STATUS_TTL, account_of, apply_proxy_pairs, capitalize,
    proxy_only_refusal, proxy_usable, publish_discovery_plugin_changed,
};

#[derive(Default)]
pub(super) struct ModelReads {
    pub(super) next: u64,
    pub(super) epoch: u64,
    pub(super) generations: HashMap<String, u64>,
    pub(super) entries: HashMap<String, ModelRead>,
}

impl ModelReads {
    pub(super) fn generation(&self, id: &str) -> (u64, u64) {
        (self.epoch, self.generations.get(id).copied().unwrap_or(0))
    }

    /// Marks `id`'s cached model list stale (SWR) so the next read triggers a background
    /// refresh while continuing to serve the previously discovered models until it finishes.
    pub(super) fn invalidate(&mut self, id: &str) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.stale = true;
        }
        let entry = self.generations.entry(id.to_owned()).or_insert(0);
        *entry += 1;
    }

    /// Marks all cached model lists stale (SWR) while keeping previously discovered models
    /// visible until re-probed.
    pub(super) fn invalidate_all(&mut self) {
        for entry in self.entries.values_mut() {
            entry.stale = true;
        }
        self.epoch += 1;
    }

    /// Removes `id`'s cached models completely (used when an account is removed or logged out).
    pub(super) fn clear(&mut self, id: &str) {
        self.entries.remove(id);
        let entry = self.generations.entry(id.to_owned()).or_insert(0);
        *entry += 1;
    }
}

pub(super) struct ModelRead {
    pub(super) identity: String,
    pub(super) ticket: u64,
    pub(super) at: Instant,
    pub(super) loading: bool,
    pub(super) stale: bool,
    pub(super) models: Vec<String>,
    pub(super) infos: Vec<ModelInfo>,
    pub(super) efforts: BTreeMap<String, Vec<String>>,
    pub(super) speeds: BTreeMap<String, Vec<ModelSpeed>>,
}

pub(super) fn model_identity(account: &Account) -> String {
    serde_json::to_string(account).unwrap()
}

fn manual_api_models(account: &Account) -> Vec<String> {
    account
        .api
        .as_ref()
        .map(|api| api.models.clone())
        .unwrap_or_default()
}

fn extract_model_fields(
    result: Vec<ModelInfo>,
) -> (
    Vec<String>,
    Vec<ModelInfo>,
    BTreeMap<String, Vec<String>>,
    BTreeMap<String, Vec<ModelSpeed>>,
) {
    let mut ids = Vec::with_capacity(result.len());
    let mut efforts = BTreeMap::new();
    let mut speeds = BTreeMap::new();
    for m in &result {
        if let Some(levels) = &m.efforts {
            efforts.insert(m.id.clone(), levels.clone());
        }
        if !m.speeds.is_empty() {
            speeds.insert(m.id.clone(), m.speeds.clone());
        }
        ids.push(m.id.clone());
    }
    (ids, result, efforts, speeds)
}

pub(super) fn set_claude_default_model(
    defaults: &StdMutex<HashMap<String, String>>,
    account_id: &str,
    ids: &[String],
) {
    let is_named = |m: &&str| !matches!(*m, "" | "default" | "auto");
    let resolved = ids
        .iter()
        .map(String::as_str)
        .find(|m| {
            is_named(m)
                && !crossagents_plugins::api_discovery::is_cross_protocol_mismatch("claude", m)
        })
        .or_else(|| ids.first().map(String::as_str).filter(is_named));
    let mut defaults = defaults.lock().unwrap();
    match resolved {
        Some(model) => {
            defaults.insert(account_id.to_owned(), model.to_owned());
        }
        None => {
            defaults.remove(account_id);
        }
    }
}

pub(super) fn cached_fresh_model_ids(
    model_reads: &StdMutex<ModelReads>,
    account: &Account,
) -> Option<Vec<String>> {
    let identity = model_identity(account);
    let reads = model_reads.lock().unwrap();
    reads
        .entries
        .get(&account.id)
        .filter(|r| !r.stale && !r.loading && r.identity == identity && r.at.elapsed() < STATUS_TTL)
        .map(|r| r.models.clone())
}

pub(super) fn is_model_read_loading(
    model_reads: &StdMutex<ModelReads>,
    account: &Account,
) -> bool {
    let identity = model_identity(account);
    let reads = model_reads.lock().unwrap();
    reads
        .entries
        .get(&account.id)
        .is_some_and(|r| !r.stale && r.loading && r.identity == identity)
}

async fn notify_models_updated(
    bus: &EventBus,
    discovery_events: &DiscoveryEventState,
    account_id: &str,
    provider: &str,
    has_models: bool,
) {
    let _ = bus
        .publish(EventKind::AccountQuotaUpdated {
            id: account_id.to_owned(),
        })
        .await;
    if has_models {
        publish_discovery_plugin_changed(bus, discovery_events, provider).await;
    }
}

pub(super) fn clear_if_logged_out(
    model_reads: &StdMutex<ModelReads>,
    id: &str,
    status: &crossagents_core::AccountStatus,
) {
    if !status.logged_in && !status.login_unknown {
        model_reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear(id);
    }
}

impl Accounts {
    pub(super) fn invalidate_model_reads(&self, id: &str) {
        self.model_reads.lock().unwrap().invalidate(id);
    }

    pub(super) fn clear_model_reads(&self, id: &str) {
        self.model_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear(id);
    }

    pub(super) fn fresh_cached_model_infos(&self, effective: &Account) -> Option<Vec<ModelInfo>> {
        let identity = model_identity(effective);
        let reads = self.model_reads.lock().unwrap();
        reads
            .entries
            .get(&effective.id)
            .filter(|r| !r.stale && !r.loading && r.identity == identity && r.at.elapsed() < STATUS_TTL)
            .map(|r| r.infos.clone())
    }

    pub(super) fn any_cached_model_infos(&self, effective: &Account) -> Vec<ModelInfo> {
        let identity = model_identity(effective);
        let reads = self.model_reads.lock().unwrap();
        if let Some(read) = reads
            .entries
            .get(&effective.id)
            .filter(|r| r.identity == identity)
            && !read.infos.is_empty()
        {
            return read.infos.clone();
        }
        manual_api_models(effective)
            .into_iter()
            .map(|id| ModelInfo {
                name: id.clone(),
                description: None,
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
                id,
            })
            .collect()
    }

    /// Spawns a background probe for `account`'s models when no fresh or active read exists.
    pub(super) fn refresh_models(&self, account: Account, provider: Arc<dyn AccountProvider>) {
        if self.ensure_usable_proxy(&account, None).is_err() {
            return;
        }
        let _ = self.ensure_model_read(&account, &provider);
    }

    /// Returns cached models for `account` (falling back to manual `api.models` before the
    /// first live probe completes) and triggers a background refresh if missing or expired.
    fn ensure_model_read(
        &self,
        account: &Account,
        provider: &Arc<dyn AccountProvider>,
    ) -> Vec<String> {
        let account = self.with_effective_proxy(account);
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
            let visible = if read.models.is_empty() {
                manual_api_models(&account)
            } else {
                read.models.clone()
            };
            if !read.stale && (read.loading || read.at.elapsed() < STATUS_TTL) {
                return visible;
            }
        }
        reads.next += 1;
        let ticket = reads.next;
        let (previous, previous_infos, previous_efforts, previous_speeds) = reads
            .entries
            .remove(&account.id)
            .map(|r| (r.models, r.infos, r.efforts, r.speeds))
            .unwrap_or_default();
        let visible = if previous.is_empty() {
            manual_api_models(&account)
        } else {
            previous.clone()
        };
        reads.entries.insert(
            account.id.clone(),
            ModelRead {
                identity,
                ticket,
                at: Instant::now(),
                loading: true,
                stale: false,
                models: previous,
                infos: previous_infos,
                efforts: previous_efforts,
                speeds: previous_speeds,
            },
        );
        drop(reads);
        let provider = provider.clone();
        let cache = self.model_reads.clone();
        let statuses = self.statuses.clone();
        let bus = self.bus.clone();
        let discovery_events = self.discovery_events.clone();
        let defaults = self.default_models.clone();
        tokio::spawn(async move {
            // No vendor CLI or network query is on GET /plugins' critical path.
            let result =
                tokio::time::timeout(Duration::from_secs(30), provider.models(&account)).await;
            let logged_out = statuses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&account.id)
                .is_some_and(|(_, status)| !status.logged_in && !status.login_unknown);
            let update = {
                let mut reads = cache.lock().unwrap();
                let Some(read) = reads
                    .entries
                    .get_mut(&account.id)
                    .filter(|r| r.ticket == ticket)
                else {
                    return;
                };
                read.loading = false;
                read.stale = false;
                read.at = Instant::now();
                match result {
                    Ok(result) => {
                        let (ids, infos, efforts, speeds) = extract_model_fields(result);
                        // Keep prior non-empty real models if a CLI probe transiently yields
                        // empty while the account has not logged out.
                        if ids.is_empty() && !read.models.is_empty() && account.api.is_none() && !logged_out {
                            None
                        } else {
                            let changed = read.models != ids
                                || read.efforts != efforts
                                || read.speeds != speeds;
                            let has_models = !ids.is_empty();
                            if account.provider == "claude" {
                                set_claude_default_model(&defaults, &account.id, &ids);
                            }
                            read.models = ids;
                            read.infos = infos;
                            read.efforts = efforts;
                            read.speeds = speeds;
                            changed.then_some(has_models)
                        }
                    }
                    Err(_) => None,
                }
            };
            if let Some(has_models) = update {
                notify_models_updated(
                    &bus,
                    &discovery_events,
                    &account.id,
                    &account.provider,
                    has_models,
                )
                .await;
            }
        });
        visible
    }

    pub async fn models(&self, id: &str) -> Result<Vec<ModelInfo>, CoreError> {
        let account = self.store().get_account(id).await?;
        self.ensure_usable_proxy(&account, None)?;
        let effective = self.with_effective_proxy(&account);
        let identity = model_identity(&effective);
        let read_generation = self.model_reads.lock().unwrap().generation(&effective.id);
        let models = self.provider(&account.provider)?.models(&effective).await;

        let update = {
            let mut reads = self.model_reads.lock().unwrap();
            if reads.generation(&effective.id) == read_generation {
                let (ids, infos, efforts, speeds) = extract_model_fields(models.clone());
                let previous = reads.entries.get(&effective.id);
                let changed = previous.is_none_or(|old| {
                    old.identity != identity
                        || old.models != ids
                        || old.efforts != efforts
                        || old.speeds != speeds
                });
                let has_models = !ids.is_empty();
                reads.next += 1;
                let ticket = reads.next;
                reads.entries.insert(
                    effective.id.clone(),
                    ModelRead {
                        identity,
                        ticket,
                        at: Instant::now(),
                        loading: false,
                        stale: false,
                        models: ids.clone(),
                        infos,
                        efforts,
                        speeds,
                    },
                );
                if effective.provider == "claude" {
                    set_claude_default_model(&self.default_models, &effective.id, &ids);
                }
                changed.then_some(has_models)
            } else {
                None
            }
        };

        for model in &models {
            self.store()
                .clear_unavailable_model(&account.provider, &account.id, &model.id)
                .await?;
        }
        if let Some(has_models) = update {
            notify_models_updated(
                &self.bus,
                &self.discovery_events,
                &effective.id,
                &effective.provider,
                has_models,
            )
            .await;
        }
        Ok(models)
    }

    /// Returns the cached discovered model IDs for `account_id` (falling back to any
    /// manually listed `api.models` before the first live probe finishes). Returns an empty
    /// list when the account is unknown or belongs to another plugin.
    pub async fn cached_account_models(&self, plugin: &str, account_id: &str) -> Vec<String> {
        let Ok(account) = self.store().get_account(account_id).await else {
            return Vec::new();
        };
        if account.provider != plugin {
            return Vec::new();
        }
        let effective = self.with_effective_proxy(&account);
        let identity = model_identity(&effective);
        let reads = self.model_reads.lock().unwrap();
        if let Some(read) = reads
            .entries
            .get(&effective.id)
            .filter(|r| r.identity == identity)
            && !read.models.is_empty()
        {
            return read.models.clone();
        }
        manual_api_models(&effective)
    }

    /// Manually listed `api.models` across all relay accounts of `plugin`.
    pub(crate) async fn manual_models(&self, plugin: &str) -> HashSet<String> {
        let Ok(accounts) = self.store().list_accounts().await else {
            return HashSet::new();
        };
        accounts
            .into_iter()
            .filter(|a| a.provider == plugin)
            .flat_map(|a| manual_api_models(&a))
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty())
            .collect()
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
            for model in self.ensure_model_read(&account, &provider) {
                if !models.contains(&model) {
                    models.push(model);
                }
            }
        }
        models
    }

    async fn collect_offered_model_map<V: Clone>(
        &self,
        plugin: &str,
        extract: impl Fn(&ModelRead) -> &BTreeMap<String, V>,
    ) -> BTreeMap<String, V> {
        let Ok(accounts) = self.store().list_accounts().await else {
            return BTreeMap::new();
        };
        let reads = self.model_reads.lock().unwrap();
        let mut by_model = BTreeMap::new();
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
            for (model, value) in extract(read) {
                by_model
                    .entry(model.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        by_model
    }

    /// Per-model reasoning effort levels reported by `plugin`'s cached account model lists.
    /// Non-blocking: reads what `offered_models` already cached; first account to report a
    /// model wins.
    pub async fn offered_model_efforts(&self, plugin: &str) -> BTreeMap<String, Vec<String>> {
        self.collect_offered_model_map(plugin, |r| &r.efforts).await
    }

    /// Per-model speed tiers reported by `plugin`'s cached account model lists, read the way
    /// [`Self::offered_model_efforts`] reads efforts: first account to report a model wins.
    /// A model with no tier is not in the map.
    pub async fn offered_model_speeds(&self, plugin: &str) -> BTreeMap<String, Vec<ModelSpeed>> {
        self.collect_offered_model_map(plugin, |r| &r.speeds).await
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
        let policy = if crossagents_drivers::process::is_explicit_proxy_url(explicit_proxy.as_deref())
        {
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
}
