use crossagents_core::McpServerSpec;
use serde_json::{Value, json};

/// How to launch `claude` for a session; the same for every process of the session.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Launch {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Run without asking (`--dangerously-skip-permissions`); otherwise every ask goes to
    /// the hub through `can_use_tool`.
    pub bypass: bool,
    /// `--permission-mode` (e.g. `acceptEdits`), from the agent's `config.permission_mode`.
    pub permission_mode: Option<String>,
    pub mcp_servers: Vec<McpServerSpec>,
    /// The session's environment (`CLAUDE_CONFIG_DIR` and the like), for finding the CLI's
    /// own MCP configuration (see [`crate::mcp_config`]).
    pub env: Vec<(String, String)>,
    /// Appended to Claude Code's system prompt.
    pub instructions: Option<String>,
    /// Which settings files Claude Code reads. Not the user's own by default: their
    /// plugins, hooks and connectors are not the agent's.
    pub setting_sources: String,
    /// Whether hooks from those settings files may run (see [`crate::hooks`]). Off by
    /// default, and then `--settings '{"disableAllHooks":true}'` is passed: the default
    /// sources still read the project's `.claude/settings.json`, whose hooks nobody approved.
    pub allow_hooks: bool,
}

/// Which conversation the process continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Start {
    /// A new session with the id we chose.
    New(String),
    Resume(String),
    /// A copy of `from` under `id`, up to and including message `at` (all of it when `None`).
    Fork {
        from: String,
        id: String,
        at: Option<String>,
    },
}

/// Which CLI is driven: Claude Code, or a fork that keeps the protocol but not every flag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Flavor {
    #[default]
    Claude,
    /// WorkBuddy's CodeBuddy CLI: it routes permission asks over the stream-json channel by
    /// itself and rejects `--permission-prompt-tool`.
    Codebuddy,
    /// Qoder CLI (`qodercli`): speaks the full stream-json control protocol (`initialize`,
    /// `can_use_tool`, `set_model`, `get_context_usage`, `get_usage_info`, `--strict-mcp-config`,
    /// `--replay-user-messages`), with `--reasoning-effort` instead of `--effort`, snake_case
    /// `--permission-mode`, and no `--verbose`. Not `--permission-prompt-tool stdio`:
    /// `qodercli >= 1.1.101` rejects it together with `--input-format stream-json`.
    Qoder,
}

/// `CODEBUDDY_*` variables a session keeps when started from inside another CodeBuddy or
/// WorkBuddy session: the ones that say how to sign in.
const CODEBUDDY_KEPT_ENV: [&str; 3] = [
    "CODEBUDDY_API_KEY",
    "CODEBUDDY_AUTH_TOKEN",
    "CODEBUDDY_INTERNET_ENVIRONMENT",
];

impl Flavor {
    /// The CLI's name, for messages.
    pub(crate) fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codebuddy => "codebuddy",
            Self::Qoder => "qodercli",
        }
    }

    /// Whether an inherited variable is withheld from the CLI. A hub started from a
    /// WorkBuddy or Qoder terminal inherits that session's vendor variables (its session id,
    /// runtime role, or config directory), which would tie the worker to the enclosing
    /// session; everything but sign-in credentials is dropped. An agent's own `env` is
    /// applied after this and can set any of them again.
    pub(crate) fn withholds(self, key: &str) -> bool {
        match self {
            Self::Codebuddy => {
                key.to_ascii_uppercase().starts_with("CODEBUDDY_")
                    && !CODEBUDDY_KEPT_ENV
                        .iter()
                        .any(|kept| kept.eq_ignore_ascii_case(key))
            }
            // Qoder's own variables and everything else that routes or signs in a CLI of the
            // person's own (`crossagents_core::is_inherited_account_env_key`): only the
            // account's environment, applied after this, reaches the CLI.
            Self::Qoder => crossagents_core::is_inherited_account_env_key(key),
            Self::Claude => crossagents_core::is_inherited_account_env_key(key),
        }
    }

    /// The host this CLI reaches through the proxy, which
    /// [`crate::process::check_proxy`] checks before a session starts.
    ///
    /// `ANTHROPIC_BASE_URL` wins when the agent's environment sets it: a relay account points
    /// Claude Code at a gateway, and the CLI then never calls the vendor at all. Only the
    /// agent's own environment counts, never the hub's: a CLI does not inherit that. Otherwise Claude Code calls `api.anthropic.com`, a CodeBuddy
    /// login talks to `www.workbuddy.cn` or `www.codebuddy.ai`, and Qoder CLI talks to
    /// `api.qoder.sh` (or `gateway.qoder.com.cn` for the mainland site).
    pub(crate) fn api_host(self, env: &[(String, String)]) -> String {
        if self == Self::Claude
            && let Some(host) = base_url_host(env)
        {
            return host;
        }
        match self {
            Self::Claude => "api.anthropic.com".to_owned(),
            Self::Codebuddy => {
                let region = env
                    .iter()
                    .rev()
                    .find(|(key, _)| key.eq_ignore_ascii_case("CODEBUDDY_INTERNET_ENVIRONMENT"))
                    .map(|(_, value)| value.clone())
                    .or_else(|| std::env::var("CODEBUDDY_INTERNET_ENVIRONMENT").ok());
                if region.as_deref() == Some("internal") {
                    "www.workbuddy.cn".to_owned()
                } else {
                    "www.codebuddy.ai".to_owned()
                }
            }
            Self::Qoder => {
                let region = env
                    .iter()
                    .rev()
                    .find(|(key, _)| key.eq_ignore_ascii_case("QODER_REGION"))
                    .map(|(_, value)| value.clone());
                if region
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case("cn"))
                {
                    "gateway.qoder.com.cn".to_owned()
                } else {
                    "api.qoder.sh".to_owned()
                }
            }
        }
    }
}

/// The host of `ANTHROPIC_BASE_URL` in the agent's own environment: the hub's is not
/// inherited by the child, so it is not read.
fn base_url_host(env: &[(String, String)]) -> Option<String> {
    let value = env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("ANTHROPIC_BASE_URL"))
        .map(|(_, value)| value.clone())?;
    let rest = value.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    // `host:port`, and `[::1]:port` for the rare IPv6 gateway.
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or(rest, |(host, _)| host),
        None => authority.split(':').next()?,
    };
    (!host.is_empty()).then(|| host.to_owned())
}

pub(crate) const DEFAULT_SETTING_SOURCES: &str = "project,local";

/// The `--settings` object a launch passes, if any: hooks off unless allowed, and for
/// Claude Code no attribution lines in the commits and pull requests it writes.
pub(super) fn launch_settings(allow_hooks: bool, flavor: Flavor) -> Option<String> {
    let mut settings = serde_json::Map::new();
    if !allow_hooks {
        settings.insert("disableAllHooks".into(), json!(true));
    }
    if flavor == Flavor::Claude {
        settings.insert("attribution".into(), json!({ "commit": "", "pr": "" }));
        settings.insert("includeCoAuthoredBy".into(), json!(false));
    }
    (!settings.is_empty()).then(|| Value::Object(settings).to_string())
}
