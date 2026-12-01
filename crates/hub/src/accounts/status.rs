use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use crossagents_api_types::{AccountUsageGroup, AccountUsageResponse, AccountUsageRow};
use crossagents_core::{
    Account, AccountProvider, AccountStatus, AgentId, AgentKey, AgentStatus, CoreError, DataSource,
    EventBus, EventKind, RateLimits, Role, TokenTotals,
};

use super::crud::session_owners;
use super::judge::{Fit, Health, expiring_of, judge_for_model_with_top, matching_top_group};
use super::models::{cached_fresh_model_ids, clear_if_logged_out, is_model_read_loading, set_claude_default_model};
use super::{
    Accounts, ORIGIN_CROSSAGENTS, OVERVIEW_PROBE_WAIT, Observation, RiskRecords, STATUS_TTL,
    Statuses, account_of,
};

impl Accounts {
    /// Records the quota an agent saw. Returns the account it belongs to when the figures
    /// changed.
    pub(super) async fn observe(&self, agent: AgentId, limits: &RateLimits) -> Option<String> {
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

    fn paused_cached_status(&self, id: &str) -> Option<AccountStatus> {
        let reason = self.risk_reason(id)?;
        let cached = self
            .statuses
            .lock()
            .unwrap()
            .get(id)
            .map(|(_, status)| status.clone());
        Some(cached.unwrap_or_else(|| paused_status(reason)))
    }

    /// Bounded status read for `/v1/quota`: returns cached status immediately (refreshing
    /// stale entries in the background) and waits at most [`OVERVIEW_PROBE_WAIT`] on a cold
    /// account before handing back a probing placeholder and letting background SSE finish.
    pub async fn status_for_overview(&self, id: &str) -> Result<AccountStatus, CoreError> {
        if let Some(status) = self.paused_cached_status(id) {
            return Ok(status);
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
        let account = self.store().get_account(id).await?;
        if self.ensure_usable_proxy(&account, None).is_err() {
            return Ok(Vec::new());
        }
        let effective = self.with_effective_proxy(&account);
        if let Some(cached) = self.fresh_cached_model_infos(&effective) {
            return Ok(cached);
        }
        match tokio::time::timeout(OVERVIEW_PROBE_WAIT, self.models(id)).await {
            Ok(result) => result,
            Err(_) => Ok(self.any_cached_model_infos(&effective)),
        }
    }

    /// The provider's view of the account, with the quota agents reported since if that is
    /// newer. The last read is served at once; when it is older than [`STATUS_TTL`] a new one
    /// starts in the background (one per account) and `account.quota_updated` says when it
    /// changed something. Only an account's first read is waited for.
    pub async fn status(&self, id: &str) -> Result<AccountStatus, CoreError> {
        // A paused account is never probed again: serve the last read, else a paused stub.
        // Reading it again would be exactly the retry the breaker exists to stop.
        if let Some(status) = self.paused_cached_status(id) {
            return Ok(status);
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
                clear_if_logged_out(&self.model_reads, id, &status);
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

    /// Whether the account has quota left, from what is already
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
        if account.provider == "cursor" && refusal.take().is_some() {
            reached = None;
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
        // : the run's lead can still put work on it.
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
    /// routing can weigh its quota instead of guessing.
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
    /// doubts.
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
    pub(super) fn refresh_status(&self, account: Account, provider: Arc<dyn AccountProvider>) {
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
        let model_reads = self.model_reads.clone();
        let risk = self.risk.clone();
        tokio::spawn(async move {
            let fresh = provider.status(&account).await;
            let (recorded, changed, signal) = record_status(&statuses, &account.id, fresh);
            clear_if_logged_out(&model_reads, &account.id, &recorded);
            if let Some(signal) = signal {
                // A login that fell away is a risk signal: pause and stop, never retry.
                record_risk_signal(&bus, &risk, &account.id, signal).await;
            }
            refreshing.lock().unwrap().remove(&account.id);
            if changed {
                let _ = bus.publish(EventKind::AccountQuotaUpdated { id: account.id.clone() }).await;
            }
            // Claude's initialize list is explicitly default-first; aliases such as
            // `default` do not identify a model and must not exclude other groups.
            if account.provider == "claude" {
                if let Some(ids) = cached_fresh_model_ids(&model_reads, &account) {
                    set_claude_default_model(&defaults, &account.id, &ids);
                } else if !is_model_read_loading(&model_reads, &account) {
                    let models = provider.models(&account).await;
                    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
                    set_claude_default_model(&defaults, &account.id, &ids);
                }
            }
        });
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
}

/// What an account reads as when it paused before any status was cached: logged out, with
/// the risk reason as the note a person sees.
pub(super) fn paused_status(reason: String) -> AccountStatus {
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
pub(super) fn record_status(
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
