use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use crossagents_core::{EgressPolicy, McpServerSpec};
use crossagents_plugins::PluginConfig;
use serde::Deserialize;

use super::{DEFAULT_PORT, Paths};

#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    hub: HubSection,
    #[serde(default)]
    accounts: AccountsSection,
    #[serde(default)]
    plugins: BTreeMap<String, PluginConfig>,
    /// Extra MCP servers every agent session gets besides the collaboration one.
    #[serde(default)]
    mcp: BTreeMap<String, McpSection>,
}

/// One `[mcp.<name>]` entry: a stdio MCP server mounted into every agent session.
///
/// ```toml
/// [mcp.imagegen]
/// command = ["node", "C:/tools/imagegen/server.mjs"]
/// env = { IMAGEGEN_HOME = "C:/tools/imagegen" }
/// ```
#[derive(Debug, Default, Deserialize)]
struct McpSection {
    /// Program and its arguments; the first item is the executable.
    #[serde(default)]
    command: Vec<String>,
    /// Environment for the server process.
    #[serde(default)]
    env: BTreeMap<String, String>,
}

impl McpSection {
    /// The spec to mount, or why this entry cannot be one.
    fn spec(&self, name: &str) -> Result<McpServerSpec, String> {
        let Some((program, args)) = self.command.split_first() else {
            return Err(format!("[mcp.{name}] has no command"));
        };
        Ok(McpServerSpec {
            name: name.to_owned(),
            command: PathBuf::from(program),
            args: args.to_vec(),
            env: self.env.clone(),
        })
    }
}

#[derive(Debug, Default, Deserialize)]
struct AccountsSection {
    codex_usage_url: Option<String>,
    egress_echo_url: Option<String>,
    egress_history_days: Option<u32>,
    egress_block_country_change: Option<bool>,
    /// Register the vendors' own logins (e.g. `~/.codex`) as accounts at startup.
    detect: Option<bool>,
    /// Egress policy for accounts that do not name one, in place of the provider default
    /// (`proxy_only` for `claude` and `codex`, `allow_direct` for the rest).
    egress_default: Option<EgressPolicy>,
    /// Per-provider overrides: `[accounts.egress_by_provider] claude = "proxy_only"`.
    #[serde(default)]
    egress_by_provider: BTreeMap<String, EgressPolicy>,
    /// Per-account overrides, which win over the provider table: `[accounts.egress_by_account]
    /// claude-work = "allow_direct"`.
    #[serde(default)]
    egress_by_account: BTreeMap<String, EgressPolicy>,
}

#[derive(Debug, Default, Deserialize)]
struct HubSection {
    port: Option<u16>,
    mcp_command: Option<Vec<String>>,
    /// Run Codex and Claude Code in runtime hosts that outlive the hub (default on).
    runtime_hosts: Option<bool>,
    /// Write every event to a JSON-lines file per day under `logs/` (default on).
    event_log: Option<bool>,
    /// Gigabytes all build output under the worktrees may reach before the hub warns; what
    /// nothing uses is reclaimed first (default 120). See
    /// `OrchestratorConfig::build_cache_limit`.
    build_cache_gb: Option<u64>,
    /// The command a new terminal runs (default: `pwsh`, else `powershell`, on Windows; `$SHELL`
    /// elsewhere).
    terminal_shell: Option<Vec<String>>,
    /// Minutes a terminal nobody is connected to, with nothing running, stays (default 120).
    terminal_idle_minutes: Option<u64>,
    /// Seconds a batch of notices stays quiet after the latest one before it wakes (default 60).
    notice_batch_quiet_secs: Option<u64>,
    /// Seconds after the earliest batched notice at which it wakes anyway (default 180).
    notice_batch_max_secs: Option<u64>,
}

/// Hub settings. `port = 0` binds a random free port.
#[derive(Debug, Clone)]
pub struct HubConfig {
    pub paths: Paths,
    pub port: u16,
    /// `[plugins.<name>]` entries: launch overrides and extra ACP plugins.
    pub plugins: BTreeMap<String, PluginConfig>,
    /// Command for the collaboration MCP server; defaults to `<this executable> mcp`.
    pub mcp_command: Option<Vec<String>>,
    /// `[mcp.<name>]` entries: further MCP servers every agent session gets, besides the
    /// collaboration one.
    pub mcp_servers: Vec<McpServerSpec>,
    /// Override of the Codex usage endpoint (`[accounts] codex_usage_url`), for tests.
    pub codex_usage_url: Option<String>,
    /// Register logged-in vendor homes (e.g. `~/.codex`) as accounts at startup
    /// (`[accounts] detect`, on by default; off in [`HubConfig::new`] so tests never touch
    /// the user's own logins).
    pub detect_accounts: bool,
    /// `[accounts] egress_default`: policy for accounts that do not name one, in place of
    /// the provider default.
    pub egress_default: Option<EgressPolicy>,
    /// `[accounts.egress_by_provider]`: overrides by provider name.
    pub egress_by_provider: BTreeMap<String, EgressPolicy>,
    /// `[accounts.egress_by_account]`: overrides by account id, which win over the
    /// provider table.
    pub egress_by_account: BTreeMap<String, EgressPolicy>,
    pub egress_echo_url: Option<String>,
    pub egress_history_days: u32,
    pub egress_block_country_change: bool,
    /// Enforce mainland-China real-IP guard before starting protected providers. Enabled in
    /// [`HubConfig::load`]; off in [`HubConfig::new`] so offline tests stay hermetic.
    pub enforce_network_guard: bool,
    /// Command that runs a runtime host (`<this executable> runtime-host`): Codex and Claude
    /// Code then run in hosts that outlive the hub, and the next hub takes them over. `None`
    /// starts them as direct children (they end with the hub). Off in [`HubConfig::new`].
    pub runtime_host: Option<Vec<String>>,
    /// Write every event to `logs/events-YYYY-MM-DD.jsonl` (`[hub] event_log`, on by default;
    /// off in [`HubConfig::new`] so tests never write to the user's log directory).
    pub event_log: bool,
    /// `[hub] build_cache_gb`, in bytes: see `OrchestratorConfig::build_cache_limit`.
    pub build_cache_limit: u64,
    /// `[hub] terminal_shell`; `None` is the system's usual shell.
    pub terminal_shell: Option<Vec<String>>,
    /// How long a terminal nobody is connected to, with nothing running, stays.
    pub terminal_idle: std::time::Duration,
    /// Quiet interval after the latest batched notice before that batch wakes an agent.
    pub notice_batch_quiet: std::time::Duration,
    /// Longest a batched notice waits after the earliest one in the batch.
    pub notice_batch_max: std::time::Duration,
}

impl HubConfig {
    /// Defaults for `paths`, without reading `config.toml`.
    pub fn new(paths: Paths, port: u16) -> Self {
        Self {
            paths,
            port,
            plugins: BTreeMap::new(),
            mcp_command: None,
            mcp_servers: Vec::new(),
            codex_usage_url: None,
            detect_accounts: false,
            egress_default: None,
            egress_by_provider: BTreeMap::new(),
            egress_by_account: BTreeMap::new(),
            egress_echo_url: None,
            egress_history_days: 0,
            egress_block_country_change: true,
            enforce_network_guard: false,
            runtime_host: None,
            event_log: false,
            build_cache_limit: crossagents_orchestrator::DEFAULT_BUILD_CACHE_LIMIT,
            terminal_shell: None,
            terminal_idle: crate::workspace::terminal::DEFAULT_IDLE,
            notice_batch_quiet: std::time::Duration::from_secs(60),
            notice_batch_max: std::time::Duration::from_secs(180),
        }
    }

    /// Reads `config.toml` if it exists; a missing file means defaults.
    pub fn load(paths: Paths) -> Result<Self> {
        let config: ConfigFile = match std::fs::read_to_string(paths.config()) {
            Ok(text) => toml::from_str(&text)
                .with_context(|| format!("invalid {}", paths.config().display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => ConfigFile::default(),
            Err(e) => return Err(e).context("cannot read config.toml"),
        };
        // Hosts and `mcp` outlive whoever started them: they run from a copy, so a build
        // can replace the executable meanwhile.
        let exe = std::env::current_exe().context("cannot locate the crossagents executable")?;
        let exe = crate::shadow::stable_exe(&paths, &exe).unwrap_or_else(|err| {
            tracing::warn!(error = %err, "cannot copy the executable; running it in place");
            exe
        });
        let runtime_host = config
            .hub
            .runtime_hosts
            .unwrap_or(true)
            .then(|| vec![exe.display().to_string(), "runtime-host".into()]);
        let mcp_command = config
            .hub
            .mcp_command
            .or_else(|| Some(vec![exe.display().to_string(), "mcp".into()]));
        // An `[mcp.<name>]` entry with no command is a mistake in the file, not a reason to
        // refuse to start: the rest of the hub works without it.
        let mut mcp_servers = Vec::with_capacity(config.mcp.len());
        for (name, section) in &config.mcp {
            match section.spec(name) {
                Ok(spec) => mcp_servers.push(spec),
                Err(why) => tracing::warn!("skipping MCP server: {why}"),
            }
        }
        Ok(Self {
            paths,
            port: config.hub.port.unwrap_or(DEFAULT_PORT),
            plugins: config.plugins,
            mcp_command,
            mcp_servers,
            codex_usage_url: config.accounts.codex_usage_url,
            detect_accounts: config.accounts.detect.unwrap_or(true),
            egress_default: config.accounts.egress_default,
            egress_by_provider: config.accounts.egress_by_provider,
            egress_by_account: config.accounts.egress_by_account,
            egress_echo_url: config.accounts.egress_echo_url,
            egress_history_days: config.accounts.egress_history_days.unwrap_or(0),
            egress_block_country_change: config
                .accounts
                .egress_block_country_change
                .unwrap_or(true),
            enforce_network_guard: true,
            runtime_host,
            event_log: config.hub.event_log.unwrap_or(true),
            build_cache_limit: config
                .hub
                .build_cache_gb
                .map_or(crossagents_orchestrator::DEFAULT_BUILD_CACHE_LIMIT, |gb| {
                    gb << 30
                }),
            terminal_shell: config
                .hub
                .terminal_shell
                .filter(|command| !command.is_empty()),
            terminal_idle: config
                .hub
                .terminal_idle_minutes
                .map_or(crate::workspace::terminal::DEFAULT_IDLE, |minutes| {
                    std::time::Duration::from_secs(minutes * 60)
                }),
            notice_batch_quiet: std::time::Duration::from_secs(
                config.hub.notice_batch_quiet_secs.unwrap_or(60),
            ),
            notice_batch_max: std::time::Duration::from_secs(
                config.hub.notice_batch_max_secs.unwrap_or(180),
            ),
        })
    }
}
