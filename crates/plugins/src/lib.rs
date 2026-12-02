//! Profiles (still called plugins in the API and config) and the drivers that run them
//!
//! A plugin entry names an agent and how to reach it. The built-in agents are description
//! files under `agents/`, compiled in ([`builtin`]): where their CLI is, how it is installed,
//! its models. An agent of your own uses the same format, dropped in as a directory with a
//! manifest ([`manifest`]) or added in `config.toml`; no code changes.
//!
//! Without a `driver` a plugin is an ACP agent (`acp-generic`). Any ACP agent can be registered from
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

pub(crate) mod account_common;
pub mod antigravity_account;
pub mod api_discovery;
pub mod builtin;
pub mod claude_account;
pub mod codebuddy_account;
pub mod codex_account;
pub mod cursor_account;
pub(crate) mod manifest;
pub mod qoder_account;
pub(crate) mod status_cache;
pub(crate) mod version;

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crossagents_core::{CoreError, Driver, DriverKind, EGRESS_ENV, EgressPolicy};
use crossagents_drivers::acp::AcpDriver;
use crossagents_drivers::antigravity_native::AntigravityDriver;
use crossagents_drivers::claude_native::ClaudeNativeDriver;
use crossagents_drivers::codebuddy_native::CodebuddyNativeDriver;
use crossagents_drivers::codex_native::CodexNativeDriver;
use crossagents_drivers::cursor_native::CursorNativeDriver;
use crossagents_drivers::locate::{Cli, Install, Locator};
use crossagents_drivers::qoder_native::QoderNativeDriver;
use serde::{Deserialize, Deserializer};

pub(crate) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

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
    text.trim()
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
    if crossagents_drivers::process::is_explicit_proxy_url(proxy)
        || egress == Some(EgressPolicy::ProxyOnly)
    {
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

pub(crate) use api_discovery::{account_api_models as api_models, api_status};

fn http_client_builder(
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> reqwest::ClientBuilder {
    let mut builder = reqwest::Client::builder().no_proxy().timeout(timeout);
    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    builder
}

/// Builds a direct (no-proxy) `reqwest::Client`, used for loopback endpoints and `AllowDirect`.
pub(crate) fn http_client_direct(
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    http_client_builder(timeout, user_agent)
        .build()
        .map_err(|e| format!("无法创建 HTTP 客户端：{e}"))
}

async fn resolve_proxy_for_egress_with_system(
    proxy: Option<&str>,
    system_proxy: Option<String>,
    egress: EgressPolicy,
) -> Result<Option<String>, String> {
    let raw = proxy.map(str::trim).filter(|s| !s.is_empty());
    match raw {
        Some(r) if r.eq_ignore_ascii_case("direct") => {
            if egress == EgressPolicy::ProxyOnly {
                return Err(
                    "为保护账号，egress=proxy_only 时禁止直连（direct）".to_owned(),
                );
            }
            Ok(Some("direct".to_owned()))
        }
        Some(r) => crossagents_drivers::socks5_bridge::resolve_cli_proxy(r)
            .await
            .map(Some)
            .map_err(|e| e.to_string()),
        None => match system_proxy {
            Some(sys) => crossagents_drivers::socks5_bridge::resolve_cli_proxy(&sys)
                .await
                .map(Some)
                .map_err(|e| e.to_string()),
            None if egress == EgressPolicy::ProxyOnly => Err(
                "为保护账号，egress=proxy_only 且未配置有效代理时拒绝直连".to_owned(),
            ),
            None => Ok(None),
        },
    }
}

/// Resolves the effective proxy URL (bridging SOCKS5 / authenticated HTTP) while failing closed
/// when `egress == EgressPolicy::ProxyOnly` and no proxy is configured (or `proxy == Some("direct")`).
pub(crate) async fn resolve_proxy_for_egress(
    proxy: Option<&str>,
    egress: EgressPolicy,
) -> Result<Option<String>, String> {
    resolve_proxy_for_egress_with_system(
        proxy,
        crossagents_drivers::process::effective_proxy_url(&[]),
        egress,
    )
    .await
}

/// Builds a `reqwest::Client` configured for `proxy` (`"direct"`, `http(s)://...`, or `None`).
/// Fails closed if a proxy is invalid or requires SOCKS (unsupported synchronously in reqwest here;
/// prefer [`http_client_for_proxy_async`] for SOCKS5 bridge support) instead of falling back direct.
pub(crate) fn http_client_for_proxy(
    proxy: Option<&str>,
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    let mut builder = http_client_builder(timeout, user_agent);
    let raw = proxy.map(str::trim).filter(|s| !s.is_empty());
    let resolved = match raw {
        Some(r) if r.eq_ignore_ascii_case("direct") => None,
        Some(r) => {
            let redacted_raw = crossagents_drivers::process::redact_proxy_url(r);
            let url = crossagents_drivers::process::normalize_proxy_url(r)
                .ok_or_else(|| format!("代理地址无效：{redacted_raw:?}，为防直连泄露已拒绝请求"))?;
            Some((url, false))
        }
        None => crossagents_drivers::process::effective_proxy_url(&[]).map(|sys| (sys, true)),
    };
    if let Some((url, from_sys)) = resolved {
        let redacted = crossagents_drivers::process::redact_proxy_url(&url);
        if !url.starts_with("http://") && !url.starts_with("https://") {
            let msg = if from_sys {
                format!(
                    "检测到系统/环境 SOCKS 代理（{redacted}），内置用量接口暂不支持 SOCKS，为防直连泄露已拒绝直连"
                )
            } else {
                format!(
                    "内置用量接口暂不支持 SOCKS 代理（{redacted}），为防直连泄露已拒绝绕过代理；请改用 http:// 代理端口"
                )
            };
            return Err(msg);
        }
        let label = if from_sys { "系统代理" } else { "代理" };
        let p = reqwest::Proxy::all(&url)
            .map_err(|e| format!("无法应用{label} {redacted:?}：{e}"))?;
        builder = builder.proxy(p);
    }
    builder
        .build()
        .map_err(|e| format!("无法创建 HTTP 客户端：{e}"))
}

/// Async `reqwest::Client` builder enforcing `egress` (failing closed when `ProxyOnly` has no
/// usable proxy or `proxy` is `"direct"`) and bridging SOCKS5 / authenticated HTTP proxies.
pub(crate) async fn http_client_for_egress_async(
    proxy: Option<&str>,
    egress: EgressPolicy,
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    match resolve_proxy_for_egress(proxy, egress).await? {
        Some(p) if !p.eq_ignore_ascii_case("direct") => {
            http_client_for_proxy(Some(&p), timeout, user_agent)
        }
        Some(_) | None => http_client_direct(timeout, user_agent),
    }
}

/// Async counterpart of [`http_client_for_proxy`] that bridges `socks5://` / `socks5h://` / `socks://`
/// through a local authenticated HTTP CONNECT bridge first so `reqwest` works seamlessly over SOCKS5.
pub async fn http_client_for_proxy_async(
    proxy: Option<&str>,
    timeout: std::time::Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    http_client_for_egress_async(proxy, EgressPolicy::AllowDirect, timeout, user_agent).await
}

/// What `CliInfo.described_by` says for one of the built-in descriptions, and for an entry
/// in `config.toml` (a plugin directory's manifest reports its own path).
pub(crate) const BUILT_IN_ORIGIN: &str = "built-in";
pub(crate) const CONFIG_ORIGIN: &str = "config.toml";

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
    /// Where the CLI is, for the native drivers.
    #[serde(default)]
    pub locate: Locator,
    /// What installing it takes; shown, never run.
    #[serde(default)]
    pub install: Install,
    /// The oldest CLI this description accepts. A machine
    /// whose CLI is older does not register the agent: no models, and the GUI says the
    /// version is too low.
    #[serde(default)]
    pub min_version: Option<String>,
    /// The upstream version series the driver was checked against (`"2.1"`), lowest first. A CLI outside them still runs, and is marked unverified.
    #[serde(default)]
    pub verified: Vec<String>,
    /// Overrides the driver's `move_cwd`: `false` for a CLI that resumes a session only in
    /// the directory it ran in.
    #[serde(default)]
    pub move_cwd: Option<bool>,
    /// Where this description came from (`built-in`, a manifest's path, `config.toml`),
    /// filled by [`PluginRegistry`]: what the install confirmation shows.
    #[serde(skip)]
    pub described_by: Option<String>,
}

impl PluginConfig {
    pub(crate) fn default_driver(&self) -> DriverKind {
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
    pub(crate) fn cli(&self) -> Cli {
        Cli::new(
            self.native_command.clone(),
            self.locate.clone(),
            self.install.clone(),
        )
        .with_description(self.described_by.clone())
    }

    /// A built-in or directory description adjusted by its `config.toml` entry.
    fn overlay(mut self, over: &PluginConfig) -> Self {
        let PluginConfig {
            command,
            models,
            model_env,
            driver,
            native_command,
            efforts,
            locate,
            install,
            min_version,
            verified,
            move_cwd,
            described_by: _,
        } = over;
        if !command.is_empty() {
            self.command = command.clone();
            // An ACP command alone means the entry is about ACP.
            if native_command.is_empty() {
                self.driver = None;
            }
        }
        if driver.is_some() {
            self.driver = *driver;
        }
        if !native_command.is_empty() {
            self.native_command = native_command.clone();
        }
        if !efforts.is_empty() {
            self.efforts = efforts.clone();
        }
        if !models.is_empty() {
            self.models = models.clone();
        }
        if model_env.is_some() {
            self.model_env = model_env.clone();
        }
        if !locate.is_empty() {
            self.locate.merge(locate);
        }
        if !install.is_empty() {
            self.install.merge(install);
        }
        if move_cwd.is_some() {
            self.move_cwd = *move_cwd;
        }
        if min_version.is_some() {
            self.min_version = min_version.clone();
        }
        if !verified.is_empty() {
            self.verified = verified.clone();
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
}

impl Profile {
    fn new(name: &str, config: PluginConfig, pinned_models: bool) -> Self {
        Self {
            name: name.to_owned(),
            config,
            pinned_models,
            drivers: Mutex::default(),
        }
    }

    fn resolve(&self, kind: DriverKind) -> Result<Resolved, CoreError> {
        let warning = None;
        let mut drivers = lock_unpoisoned(&self.drivers);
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
            DriverKind::QoderNative => Arc::new(QoderNativeDriver::new(
                &self.name,
                self.config.cli(),
                self.config.models.clone(),
            )),
        };
        drivers.insert(kind, driver.clone());
        Ok(Resolved { driver, warning })
    }
}

/// Plugins by name. Cheap to clone; clones share drivers.
#[derive(Clone, Default)]
pub struct PluginRegistry {
    profiles: BTreeMap<String, Arc<Profile>>,
}

impl PluginRegistry {
    /// The built-in plugins, adjusted and extended by `config.toml` entries.
    pub fn with_config(configs: &BTreeMap<String, PluginConfig>) -> Self {
        let mut registry = Self::builtins();
        registry.apply_configs(configs);
        registry
    }

    /// Built-ins, then plugin directories under `plugins_dir`, then `config.toml` entries;
    /// later sources win. Returns warnings for plugin manifests that were skipped.
    pub fn load(
        configs: &BTreeMap<String, PluginConfig>,
        plugins_dir: &Path,
    ) -> (Self, Vec<String>) {
        let (found, warnings) = manifest::load_dir(plugins_dir);
        let mut registry = Self::builtins();
        for (name, mut config, path) in found {
            config.described_by = Some(path.display().to_string());
            let pinned = !config.models.is_empty();
            registry.insert(&name, config, pinned);
        }
        registry.apply_configs(configs);
        (registry, warnings)
    }

    fn builtins() -> Self {
        let mut registry = Self::default();
        for (name, built_in) in builtin::all() {
            let mut config = built_in.clone();
            config.described_by = Some(BUILT_IN_ORIGIN.to_owned());
            registry.insert(name, config, false);
        }
        registry
    }

    fn apply_configs(&mut self, configs: &BTreeMap<String, PluginConfig>) {
        for (name, over) in configs {
            let (config, pinned) = match self.profiles.get(name) {
                Some(base) => {
                    let mut merged = base.config.clone().overlay(over);
                    merged.described_by = Some(CONFIG_ORIGIN.to_owned());
                    let pinned = base.pinned_models || !over.models.is_empty();
                    (merged, pinned)
                }
                None => {
                    let mut config = over.clone();
                    config.described_by = Some(CONFIG_ORIGIN.to_owned());
                    let pinned = !config.models.is_empty();
                    (config, pinned)
                }
            };
            self.insert(name, config, pinned);
        }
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
        profile.resolve(kind)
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
            .filter_map(|p| p.resolve(p.config.default_driver()).ok())
            .map(|r| r.driver)
            .collect()
    }
}

#[cfg(test)]
mod tests;
