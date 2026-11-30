//! Profiles (still called plugins in the API and config) and the drivers that run them
//! (docs/DESIGN.md §9).
//!
//! A plugin entry names an agent and how to reach it. The built-in agents are description
//! files under `agents/`, compiled in ([`builtin`]): where their CLI is, how it is installed,
//! its models. An agent of your own uses the same format, dropped in as a directory with a
//! manifest ([`manifest`]) or added in `config.toml`; no code changes.
//!
//! Without a `driver` a plugin is an ACP agent (`acp-generic`), which is what every
//! configuration written before drivers existed means. Any ACP agent can be registered from
//! `config.toml` without code:
//!
//! ```toml
//! [plugins.custom]
//! command = ["custom-agent", "--acp"]
//!
//! [plugins.codex]
//! driver = "acp-generic"    # use the codex-acp adapter instead of `codex app-server`
//! ```
//!
//! An agent can pick another driver than its plugin's default through its own `driver` field.

pub mod antigravity_account;
pub mod builtin;
pub mod claude_account;
pub mod codebuddy_account;
pub mod codex_account;
pub mod cursor_account;
pub mod manifest;
pub mod qoder_account;
pub(crate) mod status_cache;
pub mod version;

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crossagents_core::{
    Account, AccountStatus, CoreError, DataSource, Driver, DriverKind, EGRESS_ENV, EgressPolicy,
    ModelInfo,
};
use crossagents_drivers::acp::AcpDriver;
use crossagents_drivers::antigravity_native::AntigravityDriver;
use crossagents_drivers::claude_native::ClaudeNativeDriver;
use crossagents_drivers::codebuddy_native::CodebuddyNativeDriver;
use crossagents_drivers::codex_native::CodexNativeDriver;
use crossagents_drivers::cursor_native::CursorNativeDriver;
use crossagents_drivers::locate::{Cli, Install, Locator};
use crossagents_drivers::qoder_native::QoderNativeDriver;
use serde::{Deserialize, Deserializer};

pub(crate) fn deserialize_optional_driver_kind<'de, D>(
    deserializer: D,
) -> Result<Option<DriverKind>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    let Some(text) = raw else {
        return Ok(None);
    };
    let trimmed = text.trim();
    if matches!(trimmed, "gemini-native" | "with-native") {
        tracing::warn!("ignoring removed driver {trimmed:?} in plugin configuration");
        return Ok(None);
    }
    trimmed
        .parse::<DriverKind>()
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// Merges an optional per-account proxy choice (`"direct"` or a proxy URL) onto `env`,
/// stripping earlier proxy keys when overridden so account probes and logins honor it.
pub(crate) fn proxy_env_with_base(
    mut env: Vec<(String, String)>,
    proxy: Option<&str>,
    egress: Option<EgressPolicy>,
) -> Vec<(String, String)> {
    let pairs = crossagents_drivers::process::explicit_proxy_env(proxy);
    if pairs.is_empty() {
        // No explicit proxy: the account's own `proxy_only` still has to reach the probe, or a
        // missing system proxy would let it fall back to a direct connection.
        if egress == Some(EgressPolicy::ProxyOnly) && EgressPolicy::from_env(&env).is_none() {
            env.push((EGRESS_ENV.to_owned(), EgressPolicy::ProxyOnly.as_str().to_owned()));
        }
        return env;
    }
    env.retain(|(key, _)| {
        !crossagents_drivers::process::is_proxy_env_key(key)
            && !key.eq_ignore_ascii_case("NO_PROXY")
    });
    env.extend(pairs);
    if crossagents_drivers::process::is_explicit_proxy_url(proxy) {
        env.retain(|(key, _)| !key.eq_ignore_ascii_case(EGRESS_ENV));
        env.push((
            EGRESS_ENV.to_owned(),
            EgressPolicy::ProxyOnly.as_str().to_owned(),
        ));
    }
    env
}

/// Resolves `(env, env_remove)` for [`crossagents_core::LoginCommand`] from `base` plus an
/// explicit `proxy` override, turning empty removal markers (including `"direct"` proxy
/// clears) into `env_remove`.
pub(crate) fn login_env_with_proxy(
    base: Vec<(String, String)>,
    proxy: Option<&str>,
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut combined = crossagents_drivers::process::system_proxy_env();
    combined.extend(base);
    let combined = proxy_env_with_base(combined, proxy, None);
    split_login_env(combined)
}

/// Splits `(key, value)` pairs into active `env` entries and `env_remove` keys (for empty values).
pub(crate) fn split_login_env(
    pairs: Vec<(String, String)>,
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut env_remove = Vec::new();
    let mut env = BTreeMap::new();
    for (key, value) in pairs {
        if key.eq_ignore_ascii_case(EGRESS_ENV) {
            continue;
        }
        if value.is_empty() {
            env_remove.push(key);
        } else {
            env.insert(key, value);
        }
    }
    env_remove.sort();
    env_remove.dedup();
    (env, env_remove)
}

/// What a relay / API account reads as. `None` for an account with a login of its own.
///
/// "Logged in" only means a key is stored; a relay has no plan and no quota to read, and the
/// note says so. Nothing here asks the vendor, so nothing leaves the machine.
pub(crate) fn api_status(account: &Account) -> Option<AccountStatus> {
    let api = account.api.as_ref()?;
    let key_set = crossagents_core::read_api_key(&account.home).is_some();
    let place = api.host().unwrap_or_else(|| "（地址无法识别）".to_owned());
    let note = if key_set {
        format!("中转账号（{place}）：没有套餐和额度信息，「已登录」只表示已设置密钥")
    } else {
        format!("中转账号（{place}）：还没有设置密钥")
    };
    Some(AccountStatus {
        logged_in: key_set,
        auth_mode: Some("api_key".to_owned()),
        email: None,
        plan: None,
        subscription_until: None,
        rate_limits: Vec::new(),
        limit_reached: false,
        credits: None,
        limits: Vec::new(),
        reset_credits: Vec::new(),
        source: Some(DataSource::Snapshot),
        as_of: Some(chrono::Utc::now()),
        note: Some(note),
        login_unknown: false,
    })
}

/// Whether `id` can be one path component: a session id that names another place is not one.
fn is_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The files of one Claude-flavoured conversation in `home` (Claude Code and Qoder), relative
/// to it: `projects/<cwd-slug>/<session_id>.jsonl`, and the session's own directory beside it
/// (`projects/<cwd-slug>/<session_id>/`) when there is one. The directory names under
/// `projects/` are only listed to find the slug; nothing else is looked at.
pub(crate) fn project_session_files(home: &Path, session_id: &str) -> Vec<std::path::PathBuf> {
    if !is_session_id(session_id) {
        return Vec::new();
    }
    let Ok(projects) = std::fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for dir in projects.flatten() {
        let relative = Path::new("projects").join(dir.file_name());
        if dir.path().join(format!("{session_id}.jsonl")).is_file() {
            found.push(relative.join(format!("{session_id}.jsonl")));
            if dir.path().join(session_id).is_dir() {
                found.push(relative.join(session_id));
            }
        }
    }
    found
}

/// The models a relay account offers: the list the person gave it. `None` for an account with
/// a login of its own (its CLI reports the models); `Some(vec![])` for a relay without a list,
/// which leaves agents on it with the plugin's own list.
pub(crate) fn api_models(account: &Account) -> Option<Vec<ModelInfo>> {
    let api = account.api.as_ref()?;
    Some(
        api.models
            .iter()
            .map(|id| ModelInfo {
                id: id.clone(),
                name: id.clone(),
                description: None,
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
            })
            .collect(),
    )
}

/// Builds a `reqwest::Client` configured for `proxy` (`"direct"`, `http(s)://...`, or `None`).
/// Fails closed if a proxy is invalid or requires SOCKS (unsupported synchronously in reqwest here;
/// prefer [`http_client_for_proxy_async`] for SOCKS5 bridge support) instead of falling back direct.
pub fn http_client_for_proxy(
    proxy: Option<&str>,
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder().timeout(timeout);
    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    let raw = proxy.map(str::trim).filter(|s| !s.is_empty());
    match raw {
        Some(r) if r.eq_ignore_ascii_case("direct") => {
            builder = builder.no_proxy();
        }
        Some(r) => {
            let redacted_raw = crossagents_drivers::process::redact_proxy_url(r);
            let url = crossagents_drivers::process::normalize_proxy_url(r)
                .ok_or_else(|| format!("代理地址无效：{redacted_raw:?}，为防直连泄露已拒绝请求"))?;
            let redacted = crossagents_drivers::process::redact_proxy_url(&url);
            if url.starts_with("http://") || url.starts_with("https://") {
                let p = reqwest::Proxy::all(&url)
                    .map_err(|e| format!("无法应用代理 {redacted:?}：{e}"))?;
                builder = builder.no_proxy().proxy(p);
            } else {
                return Err(format!(
                    "内置用量接口暂不支持 SOCKS 代理（{redacted}），为防直连泄露已拒绝绕过代理；请改用 http:// 代理端口"
                ));
            }
        }
        None => {
            if let Some(sys) = crossagents_drivers::process::effective_proxy_url(&[]) {
                let redacted = crossagents_drivers::process::redact_proxy_url(&sys);
                if sys.starts_with("http://") || sys.starts_with("https://") {
                    let p = reqwest::Proxy::all(&sys)
                        .map_err(|e| format!("无法应用系统代理 {redacted:?}：{e}"))?;
                    builder = builder.no_proxy().proxy(p);
                } else {
                    return Err(format!(
                        "检测到系统/环境 SOCKS 代理（{redacted}），内置用量接口暂不支持 SOCKS，为防直连泄露已拒绝直连"
                    ));
                }
            } else {
                builder = builder.no_proxy();
            }
        }
    }
    builder
        .build()
        .map_err(|e| format!("无法创建 HTTP 客户端：{e}"))
}

/// Async counterpart of [`http_client_for_proxy`] that bridges `socks5://` / `socks5h://` / `socks://`
/// through a local authenticated HTTP CONNECT bridge first so `reqwest` works seamlessly over SOCKS5.
pub async fn http_client_for_proxy_async(
    proxy: Option<&str>,
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    let bridged = match proxy.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) if r.eq_ignore_ascii_case("direct") => Some(r.to_owned()),
        Some(r) => Some(
            crossagents_drivers::socks5_bridge::resolve_cli_proxy(r)
                .await
                .map_err(|e| e.to_string())?,
        ),
        None => match crossagents_drivers::process::effective_proxy_url(&[]) {
            Some(sys) if crossagents_drivers::process::is_socks_proxy_url(&sys) => Some(
                crossagents_drivers::socks5_bridge::resolve_cli_proxy(&sys)
                    .await
                    .map_err(|e| e.to_string())?,
            ),
            _ => None,
        },
    };
    http_client_for_proxy(bridged.as_deref(), timeout, user_agent)
}

/// What `CliInfo.described_by` says for one of the built-in descriptions, and for an entry
/// in `config.toml` (a plugin directory's manifest reports its own path).
pub const BUILT_IN_ORIGIN: &str = "built-in";
pub const CONFIG_ORIGIN: &str = "config.toml";

/// A plugin entry in `config.toml`. For a built-in plugin it overrides the launch commands
/// and the default driver; otherwise it defines a new plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PluginConfig {
    /// ACP launch command (`acp-generic`).
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    /// Environment variable that receives the agent's model, e.g. `ANTHROPIC_MODEL`.
    #[serde(default)]
    pub model_env: Option<String>,
    /// Default driver for this plugin's agents; `acp-generic` when absent.
    #[serde(default, deserialize_with = "deserialize_optional_driver_kind")]
    pub driver: Option<DriverKind>,
    /// Launch command for the native driver: `codex app-server` for `codex-native`,
    /// `claude` for `claude-native`, `codebuddy` (or `node <script>`) for
    /// `codebuddy-native`.
    #[serde(default)]
    pub native_command: Vec<String>,
    /// Reasoning effort levels the CLI accepts (`effort` in an agent's config), lowest
    /// first; empty when it has none. Composers offer exactly these.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// Where the CLI is, for the native drivers (docs/DESIGN.md §9.3).
    #[serde(default)]
    pub locate: Locator,
    /// What installing it takes; shown, never run.
    #[serde(default)]
    pub install: Install,
    /// The oldest CLI this description accepts (docs/research/multica.md §2.9). A machine
    /// whose CLI is older does not register the agent: no models, and the GUI says the
    /// version is too low.
    #[serde(default)]
    pub min_version: Option<String>,
    /// The upstream version series the driver was checked against (`"2.1"`), lowest first
    /// (docs/DESIGN.md §9.4). A CLI outside them still runs, and is marked unverified.
    #[serde(default)]
    pub verified: Vec<String>,
    /// Overrides the driver's `move_cwd`: `false` for a CLI that resumes a session only in
    /// the directory it ran in (docs/tasks/S1.md §3.1).
    #[serde(default)]
    pub move_cwd: Option<bool>,
    /// Where this description came from (`built-in`, a manifest's path, `config.toml`),
    /// filled by [`PluginRegistry`]: what the install confirmation shows.
    #[serde(skip)]
    pub described_by: Option<String>,
}

impl PluginConfig {
    pub fn default_driver(&self) -> DriverKind {
        self.driver.unwrap_or_default()
    }

    /// Whether the CLI that reported `version` is older than `min_version`. `false` when
    /// either is missing: a CLI that has not answered its version is not called too old.
    pub fn too_old(&self, version: Option<&str>) -> bool {
        let (Some(minimum), Some(version)) = (self.min_version.as_deref(), version) else {
            return false;
        };
        version::is_at_least(version, minimum) == Some(false)
    }

    /// Whether the CLI that reported `version` is outside every `verified` series: it still
    /// runs, the GUI just says the driver has not been checked against it. `false` when the
    /// description names no series, or the version is unknown.
    pub fn unverified(&self, version: Option<&str>) -> bool {
        if self.verified.is_empty() {
            return false;
        }
        let Some(version) = version.and_then(version::Version::parse) else {
            return false;
        };
        !self.verified.iter().any(|series| {
            version::Version::parse(series).is_some_and(|series| version.in_series(&series))
        })
    }

    /// The CLI this entry launches, found once it is first asked for.
    pub fn cli(&self) -> Cli {
        Cli::new(
            self.native_command.clone(),
            self.locate.clone(),
            self.install.clone(),
        )
        .with_description(self.described_by.clone())
    }

    /// A built-in adjusted by its `config.toml` entry: launch commands, driver, models and
    /// effort levels.
    fn overlay(mut self, over: &PluginConfig) -> Self {
        if !over.command.is_empty() {
            self.command = over.command.clone();
            // An ACP command alone means the entry is about ACP, as before drivers existed.
            if over.native_command.is_empty() {
                self.driver = None;
            }
        }
        if over.driver.is_some() {
            self.driver = over.driver;
        }
        if !over.native_command.is_empty() {
            self.native_command = over.native_command.clone();
        }
        if !over.efforts.is_empty() {
            self.efforts = over.efforts.clone();
        }
        if !over.models.is_empty() {
            self.models = over.models.clone();
        }
        if !over.locate.is_empty() {
            self.locate.merge(&over.locate);
        }
        if !over.install.is_empty() {
            self.install.merge(&over.install);
        }
        if over.move_cwd.is_some() {
            self.move_cwd = over.move_cwd;
        }
        if over.min_version.is_some() {
            self.min_version = over.min_version.clone();
        }
        if !over.verified.is_empty() {
            self.verified = over.verified.clone();
        }
        self
    }
}

/// A driver for an agent, with a note when it is not the one asked for.
pub struct Resolved {
    pub driver: Arc<dyn Driver>,
    pub warning: Option<String>,
}

/// One plugin and the drivers built for it so far. Drivers are kept: `codex-native`
/// shares one app-server process between the plugin's sessions.
struct Profile {
    name: String,
    config: PluginConfig,
    /// The model list was written by hand (`models` in `config.toml` or a manifest), so it
    /// is offered as it is rather than replaced by what the accounts report.
    pinned_models: bool,
    drivers: Mutex<HashMap<DriverKind, Arc<dyn Driver>>>,
    /// What a registry with a [`DriverWrap`] hands out for each kind: built once, then the
    /// same every time (a `RemoteDriver` per `(plugin, kind)`).
    served: Mutex<HashMap<DriverKind, Arc<dyn Driver>>>,
}

impl Profile {
    fn new(name: &str, config: PluginConfig, pinned_models: bool) -> Self {
        Self {
            name: name.to_owned(),
            config,
            pinned_models,
            drivers: Mutex::default(),
            served: Mutex::default(),
        }
    }

    fn resolve(&self, kind: DriverKind) -> Result<Resolved, CoreError> {
        let warning = None;
        let mut drivers = self.drivers.lock().expect("driver cache poisoned");
        if let Some(driver) = drivers.get(&kind) {
            return Ok(Resolved {
                driver: driver.clone(),
                warning,
            });
        }
        let driver: Arc<dyn Driver> = match kind {
            DriverKind::AcpGeneric => {
                if self.config.command.is_empty() {
                    return Err(CoreError::Unsupported(format!(
                        "plugin {:?} has no ACP command for the acp-generic driver",
                        self.name
                    )));
                }
                Arc::new(AcpDriver::new(
                    &self.name,
                    self.config.command.clone(),
                    self.config.models.clone(),
                    self.config.model_env.clone(),
                ))
            }
            DriverKind::CodexNative => Arc::new(CodexNativeDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
            DriverKind::ClaudeNative => Arc::new(ClaudeNativeDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
            DriverKind::CodebuddyNative => Arc::new(CodebuddyNativeDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
            DriverKind::CursorNative => Arc::new(CursorNativeDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
            DriverKind::AntigravityNative => Arc::new(AntigravityDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
            DriverKind::QoderNative => Arc::new(
                QoderNativeDriver::new(&self.name, self.config.cli(), self.config.models.clone())
                    .pinned(self.pinned_models),
            ),
        };
        drivers.insert(kind, driver.clone());
        Ok(Resolved { driver, warning })
    }
}

/// Wraps the drivers a registry hands out, so the hub's built-in node can serve them
/// (docs/tasks/B1-NODE.md §8 B1.2). This crate does not depend on the node crate: the hub
/// supplies the wrapper.
pub trait DriverWrap: Send + Sync {
    /// `local` is the plugin's own driver for `kind`; the result is what callers get.
    fn wrap(&self, plugin: &str, kind: DriverKind, local: Arc<dyn Driver>) -> Arc<dyn Driver>;
}

/// Plugins by name. Cheap to clone; clones share drivers.
#[derive(Clone, Default)]
pub struct PluginRegistry {
    profiles: BTreeMap<String, Arc<Profile>>,
    /// When set, `driver`, `get` and `defaults` return what it wraps; `local_driver` never does.
    wrap: Option<Arc<dyn DriverWrap>>,
}

impl PluginRegistry {
    /// Hands out wrapped drivers from now on (see [`DriverWrap`]). Clones taken before this
    /// call keep handing out the plain drivers.
    pub fn with_wrap(mut self, wrap: Arc<dyn DriverWrap>) -> Self {
        self.wrap = Some(wrap);
        self
    }

    /// The built-in plugins, adjusted and extended by `config.toml` entries.
    pub fn with_config(configs: &BTreeMap<String, PluginConfig>) -> Self {
        let mut registry = Self::default();
        for (name, built_in) in builtin::all() {
            let mut config = match configs.get(name) {
                Some(over) => built_in.clone().overlay(over),
                None => built_in.clone(),
            };
            config.described_by = Some(match configs.contains_key(name) {
                true => CONFIG_ORIGIN.to_owned(),
                false => BUILT_IN_ORIGIN.to_owned(),
            });
            let pinned = configs.get(name).is_some_and(|c| !c.models.is_empty());
            registry.insert(name, config, pinned);
        }
        for (name, config) in configs {
            if !registry.profiles.contains_key(name) {
                let mut config = config.clone();
                config.described_by = Some(CONFIG_ORIGIN.to_owned());
                let pinned = !config.models.is_empty();
                registry.insert(name, config, pinned);
            }
        }
        registry
    }

    /// Built-ins, then plugin directories under `plugins_dir`, then `config.toml` entries;
    /// later sources win. Returns warnings for plugin manifests that were skipped.
    pub fn load(
        configs: &BTreeMap<String, PluginConfig>,
        plugins_dir: &Path,
    ) -> (Self, Vec<String>) {
        let (found, warnings) = manifest::load_dir(plugins_dir);
        let mut registry = Self::with_config(configs);
        for (name, mut config, path) in found {
            // Directory plugins replace built-ins unless config.toml says otherwise.
            if !configs.contains_key(&name) {
                config.described_by = Some(path.display().to_string());
                let pinned = !config.models.is_empty();
                registry.insert(&name, config, pinned);
            }
        }
        (registry, warnings)
    }

    fn insert(&mut self, name: &str, config: PluginConfig, pinned_models: bool) {
        self.profiles.insert(
            name.to_owned(),
            Arc::new(Profile::new(name, config, pinned_models)),
        );
    }

    pub fn contains(&self, name: &str) -> bool {
        self.profiles.contains_key(name)
    }

    pub fn config(&self, name: &str) -> Option<&PluginConfig> {
        self.profiles.get(name).map(|p| &p.config)
    }

    /// Whether the plugin's models were listed by hand (`models` in its `config.toml` entry
    /// or its manifest): then they are what is offered, not what its accounts report.
    pub fn models_pinned(&self, name: &str) -> bool {
        self.profiles.get(name).is_some_and(|p| p.pinned_models)
    }

    /// The driver for an agent of plugin `name`: `driver` if the agent names one, else the
    /// plugin's default.
    pub fn driver(&self, name: &str, driver: Option<&str>) -> Result<Resolved, CoreError> {
        let profile = self.profiles.get(name).ok_or_else(|| CoreError::NotFound {
            kind: "plugin",
            id: name.to_owned(),
        })?;
        let kind = match driver {
            Some(driver) => driver.parse()?,
            None => profile.config.default_driver(),
        };
        self.serve(profile, kind)
    }

    /// The plugin's own driver for an agent of plugin `name` (as [`Self::driver`] picks it),
    /// never wrapped: what the node that serves the wrapped ones runs.
    pub fn local_driver(
        &self,
        name: &str,
        driver: Option<&str>,
    ) -> Result<Arc<dyn Driver>, CoreError> {
        let profile = self.profiles.get(name).ok_or_else(|| CoreError::NotFound {
            kind: "plugin",
            id: name.to_owned(),
        })?;
        let kind = match driver {
            Some(driver) => driver.parse()?,
            None => profile.config.default_driver(),
        };
        Ok(profile.resolve(kind)?.driver)
    }

    /// The driver `kind` of `profile` as this registry hands it out.
    fn serve(&self, profile: &Profile, kind: DriverKind) -> Result<Resolved, CoreError> {
        let local = profile.resolve(kind)?;
        let Some(wrap) = &self.wrap else {
            return Ok(local);
        };
        let mut served = profile.served.lock().expect("served driver cache poisoned");
        let driver = served
            .entry(kind)
            .or_insert_with(|| wrap.wrap(&profile.name, kind, local.driver))
            .clone();
        Ok(Resolved {
            driver,
            warning: local.warning,
        })
    }

    /// The plugin's default driver.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Driver>> {
        self.driver(name, None).ok().map(|r| r.driver)
    }

    pub fn names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }

    /// Every plugin's default driver, in name order (plugins whose driver cannot be built
    /// are skipped).
    pub fn defaults(&self) -> Vec<Arc<dyn Driver>> {
        self.profiles
            .values()
            .filter_map(|p| self.serve(p, p.config.default_driver()).ok())
            .map(|r| r.driver)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixed point of the migration (2026-10-26): field by field, what
    /// `PluginConfig::claude()/codex()/codebuddy()` returned before they went away. A change
    /// here changes behaviour, not formatting.
    #[test]
    fn the_built_in_descriptions_say_what_the_functions_said() {
        assert_eq!(builtin::all().len(), 6);

        let claude = builtin::config("claude").unwrap();
        assert_eq!(
            claude.command,
            ["npx", "-y", "@agentclientprotocol/claude-agent-acp"]
        );
        assert_eq!(claude.models, ["opus", "sonnet", "haiku"]);
        assert_eq!(claude.efforts, ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(claude.model_env.as_deref(), Some("ANTHROPIC_MODEL"));
        assert_eq!(claude.driver, Some(DriverKind::ClaudeNative));
        assert!(claude.native_command.is_empty());

        let codex = builtin::config("codex").unwrap();
        assert_eq!(
            codex.command,
            ["npx", "-y", "@agentclientprotocol/codex-acp"]
        );
        assert!(codex.models.is_empty());
        assert_eq!(codex.efforts, ["low", "medium", "high"]);
        assert_eq!(codex.model_env, None);
        assert_eq!(codex.driver, Some(DriverKind::CodexNative));
        assert!(codex.native_command.is_empty());

        let codebuddy = builtin::config("codebuddy").unwrap();
        assert!(codebuddy.command.is_empty());
        assert_eq!(
            codebuddy.models,
            [
                "default-model",
                "hy4-preview",
                "hy3",
                "deepseek-v4.1-flash",
                "glm-5.3",
                "kimi-k3-1"
            ]
        );
        assert_eq!(
            codebuddy.efforts,
            ["minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(codebuddy.driver, Some(DriverKind::CodebuddyNative));
        assert!(codebuddy.native_command.is_empty());
        // The copy inside WorkBuddy is never looked for.
        assert!(codebuddy.locate.bundled.is_empty());
    }

    #[test]
    fn builtin_macos_paths_are_platform_specific() {
        for (name, commands) in [
            ("codex", &["codex"][..]),
            ("claude", &["claude"][..]),
            ("codebuddy", &["codebuddy"][..]),
            ("cursor", &["agent", "cursor-agent"][..]),
            ("qoder", &["qodercli"][..]),
        ] {
            let locator = builtin::locator(name).unwrap();
            let macos = locator.paths.get_for("macos").unwrap();
            for command in commands {
                for prefix in ["/opt/homebrew/bin", "/usr/local/bin"] {
                    assert!(macos.contains(&format!("{prefix}/{command}")), "{name}");
                }
            }
            for path in locator.paths.get_for("windows").into_iter().flatten() {
                assert!(!path.starts_with("/opt/homebrew/") && !path.starts_with("/usr/local/"));
            }
            #[cfg(windows)]
            for path in locator.searched(&crossagents_drivers::locate::Machine::default()) {
                assert!(!path.contains("/opt/homebrew/") && !path.contains("/usr/local/"));
            }
        }
    }

    /// What a session gets from a CodeBuddy that is not installed: the description's install
    /// hint, how to sign in, and why not WorkBuddy's copy -- the sentence the driver used to
    /// hard-code, word for word.
    #[test]
    fn codebuddy_says_how_to_install_itself() {
        let cli = builtin::cli("codebuddy").unwrap();
        assert_eq!(
            cli.missing_message("codebuddy").unwrap(),
            "the CodeBuddy CLI is not installed: run `npm install -g @tencent-ai/codebuddy-code`, \
             then sign in once with `codebuddy` and `/login` (or set CODEBUDDY_API_KEY). \
             The copy inside WorkBuddy cannot run outside the WorkBuddy app."
        );
    }

    #[test]
    fn the_built_in_descriptions_say_which_versions_they_run() {
        let claude = builtin::config("claude").unwrap();
        assert_eq!(claude.min_version.as_deref(), Some("2.0.0"));
        assert_eq!(claude.verified, ["2.1"]);
        assert!(claude.too_old(Some("1.9.0")));
        assert!(!claude.too_old(Some("2.1.317 (Claude Code)")));
        assert!(!claude.unverified(Some("2.1.317 (Claude Code)")));
        assert!(claude.unverified(Some("2.2.1 (Claude Code)")));

        let codex = builtin::config("codex").unwrap();
        assert_eq!(codex.min_version.as_deref(), Some("0.100.0"));
        assert_eq!(codex.verified, ["0.158", "0.166"]);
        assert!(codex.too_old(Some("0.99.0")));

        // CodeBuddy names a verified series but no floor: no version was ever refused.
        let codebuddy = builtin::config("codebuddy").unwrap();
        assert!(codebuddy.min_version.is_none());
        assert_eq!(codebuddy.verified, ["2.173"]);
        assert!(!codebuddy.too_old(Some("1.0.0")));
        assert!(codebuddy.unverified(Some("2.174.0")));
    }

    #[test]
    fn config_can_replace_the_version_range() {
        let over: PluginConfig =
            toml::from_str("min_version = \"3.0.0\"\nverified = [\"3.0\"]").unwrap();
        let registry = PluginRegistry::with_config(&BTreeMap::from([("claude".to_owned(), over)]));
        let claude = registry.config("claude").unwrap();
        assert_eq!(claude.min_version.as_deref(), Some("3.0.0"));
        assert_eq!(claude.verified, ["3.0"]);
        // Launch commands and models are the built-in's, untouched.
        assert_eq!(claude.models, ["opus", "sonnet", "haiku"]);
    }

    #[test]
    fn config_overrides_builtins_and_adds_plugins() {
        let mut configs = BTreeMap::new();
        configs.insert(
            "claude".to_owned(),
            PluginConfig {
                command: vec!["my-claude".into()],
                ..Default::default()
            },
        );
        configs.insert(
            "mock".to_owned(),
            PluginConfig {
                command: vec!["mock-agent".into()],
                ..Default::default()
            },
        );
        let registry = PluginRegistry::with_config(&configs);
        assert_eq!(
            registry.names(),
            [
                "antigravity",
                "claude",
                "codebuddy",
                "codex",
                "cursor",
                "mock",
                "qoder",
            ]
        );
        assert_eq!(
            registry.get("claude").unwrap().models(),
            ["opus", "sonnet", "haiku"]
        );
        assert_eq!(registry.config("claude").unwrap().command, ["my-claude"]);
        assert!(registry.get("nope").is_none());
    }

    #[test]
    fn drivers_default_to_acp_and_can_be_chosen() {
        let config: PluginConfig = toml::from_str("command = [\"x\"]").unwrap();
        assert_eq!(config.driver, None);
        assert_eq!(config.default_driver(), DriverKind::AcpGeneric);

        let mut configs = BTreeMap::new();
        configs.insert(
            "codex".to_owned(),
            toml::from_str::<PluginConfig>("driver = \"codex-native\"").unwrap(),
        );
        let registry = PluginRegistry::with_config(&configs);
        // The built-in keeps its ACP command, so agents can still pick acp-generic.
        let codex = registry.driver("codex", None).unwrap();
        assert_eq!(codex.driver.kind(), DriverKind::CodexNative);
        assert!(codex.driver.capabilities().resume);
        let acp = registry.driver("codex", Some("acp-generic")).unwrap();
        assert_eq!(acp.driver.kind(), DriverKind::AcpGeneric);
        // The same driver instance is handed out each time (it owns the app-server pool).
        let again = registry.driver("codex", Some("codex-native")).unwrap();
        assert!(Arc::ptr_eq(&codex.driver, &again.driver));

        // Without config the built-in codex is native; config can move it back to ACP.
        let plain = PluginRegistry::with_config(&BTreeMap::new());
        assert_eq!(plain.get("codex").unwrap().kind(), DriverKind::CodexNative);
        configs.insert(
            "codex".to_owned(),
            toml::from_str::<PluginConfig>("driver = \"acp-generic\"").unwrap(),
        );
        let acp = PluginRegistry::with_config(&configs);
        assert_eq!(acp.get("codex").unwrap().kind(), DriverKind::AcpGeneric);
        // So does an entry that only replaces the ACP command.
        configs.insert(
            "codex".to_owned(),
            toml::from_str::<PluginConfig>("command = [\"my-codex-acp\"]").unwrap(),
        );
        let custom = PluginRegistry::with_config(&configs);
        assert_eq!(custom.get("codex").unwrap().kind(), DriverKind::AcpGeneric);
    }

    #[test]
    fn claude_defaults_to_its_native_driver_and_unknown_drivers_fail() {
        let registry = PluginRegistry::with_config(&BTreeMap::new());
        assert_eq!(
            registry.get("claude").unwrap().kind(),
            DriverKind::ClaudeNative
        );
        let acp = registry.driver("claude", Some("acp-generic")).unwrap();
        assert_eq!(acp.driver.kind(), DriverKind::AcpGeneric);
        assert!(acp.warning.is_none());
        assert!(matches!(
            registry.driver("claude", Some("nope")),
            Err(CoreError::Unsupported(_))
        ));
        assert!(toml::from_str::<PluginConfig>("driver = \"nope\"").is_err());
    }

    #[test]
    fn built_ins_declare_their_effort_levels_and_config_can_replace_them() {
        let registry = PluginRegistry::with_config(&BTreeMap::new());
        let efforts = |name: &str| registry.config(name).unwrap().efforts.clone();
        assert_eq!(efforts("claude"), ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(efforts("codex"), ["low", "medium", "high"]);
        assert_eq!(
            efforts("codebuddy"),
            ["minimal", "low", "medium", "high", "xhigh", "max"]
        );
        let over: PluginConfig = toml::from_str(r#"efforts = ["minimal", "low", "high"]"#).unwrap();
        let registry = PluginRegistry::with_config(&BTreeMap::from([("codex".to_owned(), over)]));
        assert_eq!(
            registry.config("codex").unwrap().efforts,
            ["minimal", "low", "high"]
        );
    }

    #[test]
    fn config_can_replace_a_built_in_model_list() {
        let plain = PluginRegistry::with_config(&BTreeMap::new());
        assert!(!plain.models_pinned("codebuddy"));
        let over: PluginConfig = toml::from_str(r#"models = ["hy3", "glm-5.3"]"#).unwrap();
        let registry =
            PluginRegistry::with_config(&BTreeMap::from([("codebuddy".to_owned(), over)]));
        assert_eq!(
            registry.get("codebuddy").unwrap().models(),
            ["hy3", "glm-5.3"]
        );
        assert!(registry.models_pinned("codebuddy"));
        assert!(!registry.models_pinned("codex"));
    }

    #[test]
    fn codebuddy_is_built_in_and_runs_on_its_native_driver() {
        let registry = PluginRegistry::with_config(&BTreeMap::new());
        let driver = registry.get("codebuddy").unwrap();
        assert_eq!(driver.kind(), DriverKind::CodebuddyNative);
        // The same protocol as Claude Code: sessions stream, resume, fork and ask.
        let capabilities = driver.capabilities();
        assert!(capabilities.streaming && capabilities.resume && capabilities.fork);
        assert!(capabilities.permission_callback && capabilities.mcp);
        assert!(!driver.models().is_empty());
        // Without a native command it finds the CLI itself.
        assert!(
            registry
                .config("codebuddy")
                .unwrap()
                .native_command
                .is_empty()
        );
    }

    #[test]
    fn cursor_is_built_in_and_keeps_acp_as_a_fallback() {
        let registry = PluginRegistry::with_config(&BTreeMap::new());
        let driver = registry.get("cursor").unwrap();
        assert_eq!(driver.kind(), DriverKind::CursorNative);
        assert!(driver.capabilities().resume && driver.capabilities().mcp);
        // `result.usage` gives the driver per-turn tokens; per-action permissions do not exist.
        assert!(!driver.capabilities().permission_callback && driver.capabilities().usage);
        assert!(!driver.models().is_empty());
        let config = registry.config("cursor").unwrap();
        assert!(config.efforts.is_empty());
        assert_eq!(config.command, ["agent", "acp"]);
        assert_eq!(
            registry
                .driver("cursor", Some("acp-generic"))
                .unwrap()
                .driver
                .kind(),
            DriverKind::AcpGeneric
        );
    }

    #[test]
    fn a_conversations_own_files_are_found_by_session_id_and_nothing_else() {
        use crossagents_core::AccountProvider as _;
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects").join("-work-repo");
        std::fs::create_dir_all(project.join("sess-1")).unwrap();
        std::fs::write(project.join("sess-1.jsonl"), "{}\n").unwrap();
        std::fs::write(project.join("sess-1").join("tool-result.txt"), "x").unwrap();
        std::fs::write(project.join("other.jsonl"), "{}\n").unwrap();
        std::fs::write(home.path().join(".credentials.json"), "secret").unwrap();

        // Claude Code and Qoder: the transcript and the session's own directory.
        for found in [
            claude_account::ClaudeAccounts::default().session_files(home.path(), "sess-1"),
            qoder_account::QoderAccounts::new(None).session_files(home.path(), "sess-1"),
        ] {
            assert_eq!(
                found,
                [
                    Path::new("projects/-work-repo/sess-1.jsonl"),
                    Path::new("projects/-work-repo/sess-1"),
                ]
            );
        }
        assert!(claude_account::ClaudeAccounts::default()
            .session_files(home.path(), "unknown")
            .is_empty());
        // An id that names another place finds nothing.
        for bad in ["../x", "a/b", "", ".."] {
            assert!(project_session_files(home.path(), bad).is_empty(), "{bad:?}");
        }

        // Codex: the rollout file of the thread, wherever the date put it.
        let day = home.path().join("sessions/2026/10/21");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-2026-10-21T01-02-03-thread-9.jsonl"), "{}\n").unwrap();
        std::fs::write(day.join("rollout-2026-10-21T01-02-04-thread-8.jsonl"), "{}\n").unwrap();
        let found = codex_account::CodexAccounts::default().session_files(home.path(), "thread-9");
        assert_eq!(
            found,
            [Path::new("sessions/2026/10/21/rollout-2026-10-21T01-02-03-thread-9.jsonl")]
        );
        assert!(codex_account::CodexAccounts::default()
            .session_files(home.path(), "thread-1")
            .is_empty());
    }

    #[test]
    fn a_proxy_only_account_without_a_proxy_hands_its_policy_to_the_probe() {
        // With no proxy named anywhere, the probe must still see `proxy_only` and fail, not
        // fall back to a direct connection; an unset or allow_direct account gets no marker.
        let pinned = proxy_env_with_base(vec![], None, Some(EgressPolicy::ProxyOnly));
        assert_eq!(EgressPolicy::from_env(&pinned), Some(EgressPolicy::ProxyOnly));
        let unset = proxy_env_with_base(vec![], None, None);
        assert_eq!(EgressPolicy::from_env(&unset), None);
        let allowed = proxy_env_with_base(vec![], None, Some(EgressPolicy::AllowDirect));
        assert_eq!(EgressPolicy::from_env(&allowed), None);
    }

    #[test]
    fn http_client_for_proxy_rejects_socks_and_invalid_urls_without_direct_fallback() {
        let socks = http_client_for_proxy(
            Some("socks5://127.0.0.1:1080"),
            std::time::Duration::from_secs(5),
            None,
        );
        assert!(socks.is_err(), "SOCKS must fail closed");
        let invalid = http_client_for_proxy(
            Some("://bad"),
            std::time::Duration::from_secs(5),
            None,
        );
        assert!(invalid.is_err(), "invalid proxy URL must fail closed");
        let client = http_client_for_proxy(
            Some("http://127.0.0.1:7890"),
            std::time::Duration::from_secs(5),
            None,
        );
        assert!(client.is_ok());
        assert!(
            http_client_for_proxy(
                Some("direct"),
                std::time::Duration::from_secs(5),
                None,
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn http_client_for_proxy_async_bridges_socks5_and_redacts_errors() {
        let client = http_client_for_proxy_async(
            Some("socks5://bob:s3cr3t@127.0.0.1:31080"),
            std::time::Duration::from_secs(5),
            None,
        )
        .await;
        assert!(client.is_ok(), "{client:?}");
        let err = http_client_for_proxy(
            Some("socks5://bob:s3cr3t@127.0.0.1:31080"),
            std::time::Duration::from_secs(5),
            None,
        )
        .unwrap_err();
        assert!(!err.contains("s3cr3t"), "password leaked: {err}");
        assert!(err.contains("bob:***@127.0.0.1:31080"), "{err}");
    }

    #[test]
    fn proxy_env_with_base_marks_explicit_proxy_as_proxy_only() {
        let env = proxy_env_with_base(vec![], Some("http://127.0.0.1:7890"), None);
        assert!(
            env.iter()
                .any(|(k, v)| k == EGRESS_ENV && v == "proxy_only"),
            "{env:?}"
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "https_proxy" && v == "http://127.0.0.1:7890"),
            "{env:?}"
        );
        let direct = proxy_env_with_base(vec![], Some("direct"), None);
        assert!(
            !direct.iter().any(|(k, _)| k == EGRESS_ENV),
            "direct must not force proxy_only: {direct:?}"
        );
    }

    #[test]
    fn qoder_is_built_in_and_runs_on_its_native_driver() {
        let registry = PluginRegistry::with_config(&BTreeMap::new());
        let driver = registry.get("qoder").unwrap();
        assert_eq!(driver.kind(), DriverKind::QoderNative);
        let caps = driver.capabilities();
        assert!(
            caps.streaming
                && caps.interrupt
                && caps.mcp
                && caps.resume
                && caps.move_cwd
                && caps.fork
                && caps.set_model
                && caps.usage
                && caps.rate_limits
                && caps.permission_callback
                && caps.compaction
        );
        assert!(!caps.steer);
        assert!(!driver.models().is_empty());
        let config = registry.config("qoder").unwrap();
        assert_eq!(
            config.efforts,
            ["none", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(config.command, ["qodercli", "--acp"]);
        assert_eq!(
            registry
                .driver("qoder", Some("acp-generic"))
                .unwrap()
                .driver
                .kind(),
            DriverKind::AcpGeneric
        );
    }

    /// Hands back the driver it was given, counting the calls.
    #[derive(Default)]
    struct Counting(std::sync::atomic::AtomicUsize);

    impl DriverWrap for Counting {
        fn wrap(
            &self,
            _plugin: &str,
            _kind: DriverKind,
            local: Arc<dyn Driver>,
        ) -> Arc<dyn Driver> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            local
        }
    }

    #[test]
    fn a_wrapped_registry_wraps_each_driver_once_and_local_drivers_are_never_wrapped() {
        let plugins = PluginRegistry::with_config(&BTreeMap::new());
        let counting = Arc::new(Counting::default());
        let wrapped = plugins.clone().with_wrap(counting.clone());

        let first = wrapped.driver("claude", None).unwrap().driver;
        let again = wrapped.driver("claude", None).unwrap().driver;
        assert!(Arc::ptr_eq(&first, &again), "one driver per (plugin, kind)");
        assert_eq!(counting.0.load(std::sync::atomic::Ordering::SeqCst), 1);

        wrapped.defaults();
        assert_eq!(
            counting.0.load(std::sync::atomic::Ordering::SeqCst),
            plugins.names().len(),
            "defaults wrap the plugins' drivers, each once"
        );
        wrapped.defaults();
        assert_eq!(
            counting.0.load(std::sync::atomic::Ordering::SeqCst),
            plugins.names().len()
        );

        // The node's own calls go through the local form, which is never wrapped, and a
        // clone taken before the wrap hands out the plain drivers.
        let local = wrapped.local_driver("claude", None).unwrap();
        assert_eq!(local.kind(), DriverKind::ClaudeNative);
        assert_eq!(
            counting.0.load(std::sync::atomic::Ordering::SeqCst),
            plugins.names().len()
        );
        assert!(plugins.get("claude").is_some());
        assert_eq!(
            counting.0.load(std::sync::atomic::Ordering::SeqCst),
            plugins.names().len()
        );
    }
}
