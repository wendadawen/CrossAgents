use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::stated;

/// Adds an account. Without `home`, a fresh home under the CrossAgents directory is used
/// (`<data>/accounts/<id>/`); the CLI's own directory (`~/.codex`, `~/.claude`, …) is never
/// accepted. With `api`, the account is a relay (Claude and Codex only): it is logged in once
/// its key is set, and has no plan or quota.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateAccountRequest {
    pub id: String,
    pub provider: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub home: Option<String>,
    /// A relay / API account. The key is stored on the hub machine only and is never
    /// returned.
    #[serde(default)]
    #[ts(optional)]
    pub api: Option<CreateAccountApi>,
}

/// The relay of a new API account.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateAccountApi {
    pub base_url: String,
    pub key: String,
    /// The models agents on this account are offered; empty means the plugin's own list.
    #[serde(default)]
    pub models: Vec<String>,
}

impl std::fmt::Debug for CreateAccountApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateAccountApi")
            .field("base_url", &self.base_url)
            .field("key", &"<redacted>")
            .field("models", &self.models)
            .finish()
    }
}

/// `POST /v1/accounts/{id}/update`: edits an account's display label and/or renames its id,
/// and for an API account its relay. A key that is left out stays unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateAccountRequest {
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub label: Option<String>,
    /// Changes of an API account's relay; each part that is left out stays as it is.
    #[serde(default)]
    #[ts(optional)]
    pub api: Option<UpdateAccountApi>,
}

/// What may change of an API account's relay.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateAccountApi {
    #[serde(default)]
    #[ts(optional)]
    pub base_url: Option<String>,
    /// A new key replaces the stored one; leave it out to keep the stored key.
    #[serde(default)]
    #[ts(optional)]
    pub key: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub models: Option<Vec<String>>,
}

impl std::fmt::Debug for UpdateAccountApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateAccountApi")
            .field("base_url", &self.base_url)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .field("models", &self.models)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListAccountsResponse {
    pub accounts: Vec<crossagents_core::Account>,
}

/// Outcome of the most recent explicit self-check run for an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AccountSelfCheck {
    /// Whether a self-check is currently running for this account.
    pub checking: bool,
    /// `ok`, `auth_required`, `quota_error`, `network_error`, `protocol_failed`, or `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub latency_ms: Option<u64>,
}

/// One account with its live status and models. `GET /v1/quota` lists every account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AccountQuota {
    pub account: crossagents_core::Account,
    pub status: crossagents_core::AccountStatus,
    #[serde(default)]
    pub models: Vec<crossagents_core::ModelInfo>,
    /// Agents (by id) that run on this account (named in their config, or using the provider's
    /// own login).
    pub agents: Vec<crossagents_core::AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub egress: Option<EgressFingerprint>,
    /// Why the risk breaker paused this account, when it did; the person reads it in the
    /// GUI and only a person re-arms the account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub at_risk: Option<String>,
    /// Why a session on this account is held until a person confirms the exit country
    /// change, when one is pending. Written by the hub,
    /// not read off the notice text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub egress_block: Option<String>,
    /// Most recent explicit self-check state for this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub self_check: Option<AccountSelfCheck>,
}

/// Latest observed network exit for an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EgressFingerprint {
    pub ip: Option<String>,
    pub asn: Option<String>,
    pub country: Option<String>,
    pub via_proxy: Option<bool>,
    pub changed_at: Option<DateTime<Utc>>,
}

/// One candidate network exit (direct or proxy) discovered or saved on this machine,
/// along with the IP and country observed through it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EgressCandidate {
    /// `"direct"` for a direct connection without proxy, or a proxy URL (e.g. `"http://127.0.0.1:7890"`).
    pub value: String,
    /// Display label, e.g. `"直连"`, `"系统代理"`, `"本机 :7890"`, or a user-given name.
    pub label: String,
    /// `"direct"`, `"system"`, `"env"`, `"local"`, or `"custom"`.
    pub source: String,
    /// Observed public exit IP, when the probe succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ip: Option<String>,
    /// Observed two-letter ISO country code (`"US"`, `"HK"`, `"SG"`, `"JP"`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub country: Option<String>,
    /// Observed ASN (`"AS13335"`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asn: Option<String>,
    /// Round-trip latency of the probe in milliseconds, when it answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub latency_ms: Option<u64>,
    /// Why the probe failed, when the candidate did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// `GET /v1/egress/candidates`: discovered and saved exit routes with their live IP/country.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EgressCandidatesResponse {
    pub candidates: Vec<EgressCandidate>,
}

/// `POST /v1/egress/proxies`: add, rename or remove a custom proxy in the candidate pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SaveEgressProxyRequest {
    pub url: String,
    #[serde(default)]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub remove: Option<bool>,
}

/// `POST /v1/accounts/{id}/egress`: set an account's proxy override (`None` = follow default,
/// `"direct"` = direct connection, `"http://..."` = specific proxy) and/or egress policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetAccountEgressRequest {
    #[serde(default, deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "string | null")]
    pub proxy: Option<Option<String>>,
    #[serde(default, deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "import('./EgressPolicy').EgressPolicy | null")]
    pub egress: Option<Option<crossagents_core::EgressPolicy>>,
}

/// Real verified exit IP probe for the default route or a specific account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExitProbeInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub via_proxy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// Per-account proxy setting and real verified exit IP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AccountNetworkEntry {
    pub account_id: String,
    pub provider: String,
    pub label: String,
    /// Masked login email from cached account status, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email: Option<String>,
    /// Subscription plan name from cached account status, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<String>,
    /// Cached login state, if status has been read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub logged_in: Option<bool>,
    /// Explicit account proxy override (`None` = follow default, `"direct"`, or proxy URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub proxy: Option<String>,
    /// Effective proxy choice after resolving account -> hub default -> system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective_proxy: Option<String>,
    /// Whether anti-China-direct protection is enabled for this provider.
    pub cn_guard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit: Option<ExitProbeInfo>,
}

/// `GET /v1/network`: unified network & proxy overview across default route and all accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NetworkOverview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detected_system_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_exit: Option<ExitProbeInfo>,
    #[serde(default)]
    pub cn_guard_providers: Vec<String>,
    #[serde(default)]
    pub candidates: Vec<EgressCandidate>,
    #[serde(default)]
    pub accounts: Vec<AccountNetworkEntry>,
}

/// `POST /v1/network`: update default hub proxy and/or anti-China-direct protected providers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateNetworkRequest {
    #[serde(default, deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "string | null")]
    pub default_proxy: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cn_guard_providers: Option<Vec<String>>,
}

/// `POST /v1/network/probe`: verify live exit IP for a single account or for default + all accounts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProbeNetworkRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QuotaResponse {
    pub accounts: Vec<AccountQuota>,
    /// Account providers the hub supports, for adding accounts.
    pub providers: Vec<String>,
}

/// How account token usage is grouped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AccountUsageGroup {
    #[default]
    Day,
    Model,
    /// CrossAgents sessions vs. the vendor's own tools.
    Origin,
    Agent,
    Run,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AccountUsageRow {
    pub key: String,
    pub totals: crossagents_core::TokenTotals,
    pub cache_hit_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AccountUsageResponse {
    pub by: AccountUsageGroup,
    pub rows: Vec<AccountUsageRow>,
    pub total: crossagents_core::TokenTotals,
    pub total_cache_hit_rate: f64,
}

/// A login was started; the human finishes it in the browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LoginStarted {
    /// The page to open, when the login tool printed one.
    pub url: Option<String>,
    /// What runs, for display.
    pub command: String,
    /// Set when the hub cannot run the login for you (it happens inside the vendor's
    /// interactive CLI): what to type in a terminal, in order. Nothing was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub manual: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RearmAccountResponse {
    pub rearmed: bool,
}
