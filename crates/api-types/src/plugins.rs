use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Explicit model visibility configuration for a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "mode", content = "models", rename_all = "snake_case")]
pub enum ModelSelection {
    All,
    None,
    Selected(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PluginInfo {
    pub name: String,
    /// The models offered: [`Self::all_models`] narrowed to those picked on the settings
    /// page (all of them when none are).
    pub models: Vec<String>,
    /// Every model it can run: what its logins report, else its configured or built-in
    /// list.
    #[serde(default)]
    pub all_models: Vec<String>,
    /// The models picked on the settings page; `None` when all are offered.
    #[serde(default)]
    pub shown: Option<Vec<String>>,
    /// `all_models` is the list set in `config.toml`, not what the logins report; each
    /// login is then offered this list too.
    #[serde(default)]
    pub models_pinned: bool,
    /// The driver its agents use unless they name another.
    pub driver: crossagents_core::DriverKind,
    pub capabilities: crossagents_core::Capabilities,
    /// Whether the hub holds more than one account of this vendor (`POST /v1/accounts` takes
    /// a second one): `true` for Claude, Codex and Qoder. `false` for a vendor that only has
    /// the machine's own login (Antigravity, Cursor, CodeBuddy: exactly one account, a second
    /// is refused), and for a plugin that has no accounts at all. A client hides 「添加账号」
    /// when it is `false`.
    #[serde(default)]
    pub multi_account: bool,
    /// Reasoning effort levels its agents may ask for, lowest first; empty when none.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// Per-model effort levels, when the CLI reports them (`with-cli model list` names the
    /// levels each model takes): a model named here takes exactly these, which may be none at
    /// all; one not named takes `efforts`.
    #[serde(default)]
    pub efforts_by_model: std::collections::BTreeMap<String, Vec<String>>,
    /// Per-model speed tiers besides the standard one (Codex's Fast and Ultrafast), as the
    /// logins report them; a model not named here has none.
    #[serde(default)]
    pub speeds_by_model: std::collections::BTreeMap<String, Vec<crossagents_core::ModelSpeed>>,
    /// Where its CLI is on this machine, for native drivers; `None` for ACP agents
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli: Option<CliInfo>,
}

/// Where a native driver's CLI is on this machine, and how to install it when it is not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CliInfo {
    pub installed: bool,
    /// A version probe is running now: `version` is empty until it answers, so a client says
    /// "asking" rather than "unknown".
    #[serde(default)]
    pub probing: bool,
    /// The file that was found: the CLI's own entry point, even when it is run through
    /// `node`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Where it came from: `config`, `env`, `path`, `native` or `bundled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    /// What the CLI printed for its version; `None` while it has not answered yet (the first
    /// probe runs in the background) or when it did not answer in time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    /// The command that installs it (shown, never run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_hint: Option<String>,
    /// Where to read more about installing and signing in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub docs: Option<String>,
    /// The install method that put it here (`native`, `npm`), when its path says which one
    /// did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installed_via: Option<String>,
    /// The command this machine would run to install it, as argv: what the confirmation box
    /// shows before anything runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_command: Option<Vec<String>>,
    /// The command this machine would run to upgrade it, as argv; absent when it cannot be
    /// upgraded here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub upgrade_command: Option<Vec<String>>,
    /// Whether the GUI offers an upgrade button.
    #[serde(default)]
    pub can_upgrade: bool,
    /// `install` or `upgrade` while one is running for this plugin now; absent when nothing
    /// is. The hub keeps it in memory only: after a restart nothing is running, so it is
    /// empty again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installing: Option<String>,
    /// Where the description came from: `built-in`, a manifest's path, or `config.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub described_by: Option<String>,
    /// The oldest CLI the description accepts; absent when it names none
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min_version: Option<String>,
    /// The CLI found here is older than `min_version`: its agent is not registered, so no
    /// models are offered and the row says the version is too low.
    #[serde(default)]
    pub below_minimum: bool,
    /// The upstream version series the driver was checked against (`"2.1"`); absent when
    /// the description names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub verified: Option<Vec<String>>,
    /// The CLI's version is outside those series: it still runs, the row says it is
    /// unverified. False when no series is named or the version is unknown.
    #[serde(default)]
    pub unverified: bool,
    /// How this version stands by what it did here: `verified` (the series the driver was
    /// checked against), `known_good` (a session ran on it), `untried` or `protocol_failed`
    /// (its latest run could not be talked to). Absent when the version is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version_status: Option<String>,
    /// When a session last got an event of this version's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_ok_at: Option<DateTime<Utc>>,
    /// When this version last failed in a way only a protocol change explains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_protocol_fail_at: Option<DateTime<Utc>>,
    /// What that failure said, when `version_status` is `protocol_failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub protocol_fail_message: Option<String>,
    /// The version that last worked here, when this one failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_good_version: Option<String>,
    /// A self-check (`POST /v1/plugins/{name}/self-check`) is running now.
    #[serde(default)]
    pub self_checking: bool,
    /// Structured result of the latest end-to-end self-check (`ok`, `auth_required`,
    /// `quota_error`, `network_error`, `protocol_failed`, `failed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub self_check_status: Option<String>,
    /// Human-readable message from the latest self-check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub self_check_message: Option<String>,
    /// When the latest self-check finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub self_check_at: Option<DateTime<Utc>>,
    /// Round-trip duration of the latest self-check in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub self_check_latency_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListPluginsResponse {
    pub plugins: Vec<PluginInfo>,
}

/// `POST /v1/plugins/{name}/install` and `.../upgrade`: accepted, running in the background.
/// How it went arrives on the event stream (`cli.install.*`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CliInstallAccepted {
    pub plugin: String,
    /// `install` or `upgrade`.
    pub action: String,
    /// The exact argv being run: the same one `cli.install.started` carries.
    pub argv: Vec<String>,
}

/// `POST /v1/plugins/{name}/models`: the models to offer; `null` offers them all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetPluginModelsRequest {
    pub shown: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListToolsResponse {
    pub tools: Vec<crossagents_core::ToolInfo>,
}

// ---------------------------------------------------------------------------------------
// The built-in browser

/// `POST /v1/browser/requests/{id}/claim`: the first 200 takes the request, any later one
/// is a 409. The caller is the GUI's connection, read from its credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BrowserClaimResponse {
    pub ok: bool,
}

/// `POST /v1/browser/requests/{id}/result`: what the GUI did with a request. `output` is the
/// tool's own output (`browser_screenshot` answers `{image_base64, mime}`); `error` says why
/// it failed, and one that starts with `human_control:` is passed to the agent as it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BrowserResultRequest {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}
