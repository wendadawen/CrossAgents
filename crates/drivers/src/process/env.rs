//! Environment, `PATH`, and proxy configuration helpers for child processes.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossagents_core::EgressPolicy;
use crossagents_core::process::NoWindow;
use tokio::process::Command;

/// Proxy settings for vendor CLIs that do not read the system proxy themselves (Claude
/// Code): the Windows/macOS system proxy as both uppercase and lowercase `HTTPS_PROXY` /
/// `HTTP_PROXY` / `ALL_PROXY`, with local addresses exempt so agents still reach the hub.
/// Empty when there is no system proxy and the hub's own environment names none; when it does
/// name one, children inherit it and only the loopback exemption is added.
pub fn system_proxy_env() -> Vec<(String, String)> {
    system_proxy_env_with(false)
}

/// [`system_proxy_env`] for a child that runs under the session environment `env`.
///
/// Under [`EgressPolicy::ProxyOnly`] the child's `NO_PROXY` is only [`LOCAL_BYPASS`]: the
/// hub's own `NO_PROXY` entries are not inherited, so nothing but loopback can go direct.
/// Any other policy (or none) gets [`system_proxy_env`] unchanged.
pub fn system_proxy_env_for(env: &[(String, String)]) -> Vec<(String, String)> {
    system_proxy_env_with(EgressPolicy::from_env(env) == Some(EgressPolicy::ProxyOnly))
}

fn system_proxy_env_with(proxy_only: bool) -> Vec<(String, String)> {
    let no_proxy = || {
        if proxy_only {
            loopback_no_proxy_env_both()
        } else {
            no_proxy_env_both()
        }
    };
    if names_a_proxy() {
        // The proxy is inherited, but loopback still has to bypass it: the agent's MCP
        // server is `crossagents mcp` talking to the hub on 127.0.0.1.
        return no_proxy();
    }
    let Some(proxy) = system_proxy() else {
        return if proxy_only { no_proxy() } else { Vec::new() };
    };
    let mut env = vec![
        ("https_proxy".into(), proxy.clone()),
        ("http_proxy".into(), proxy.clone()),
        ("all_proxy".into(), proxy.clone()),
        ("HTTPS_PROXY".into(), proxy.clone()),
        ("HTTP_PROXY".into(), proxy.clone()),
        ("ALL_PROXY".into(), proxy),
    ];
    env.extend(no_proxy());
    env
}

/// `NO_PROXY` / `no_proxy` set to [`LOCAL_BYPASS`] alone, ignoring what the hub inherited.
pub(super) fn loopback_no_proxy_env_both() -> Vec<(String, String)> {
    vec![
        ("no_proxy".to_owned(), LOCAL_BYPASS.to_owned()),
        ("NO_PROXY".to_owned(), LOCAL_BYPASS.to_owned()),
    ]
}

/// The Windows/macOS system proxy URL when enabled, or `None`.
pub fn system_proxy_url() -> Option<String> {
    system_proxy()
}

/// Validates and normalizes a proxy setting: `"direct"` stays `"direct"`, and a host:port
/// or proxy URL (including optional `user:pass@` credentials) becomes
/// `<scheme>://[user:pass@]<host>:<port>`.
pub fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("direct") {
        return Some("direct".to_owned());
    }
    let parsed = ProxyUrl::parse(trimmed)?;
    if !matches!(
        parsed.scheme.as_str(),
        "http" | "https" | "socks" | "socks4" | "socks4a" | "socks5" | "socks5h"
    ) {
        return None;
    }
    Some(parsed.url)
}

/// Redacts any embedded password from a proxy URL (`http://user:pass@host:18080` →
/// `http://user:***@host:18080`) for safe display in logs, UI labels, and errors.
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("direct") {
        return "direct".to_owned();
    }
    if let Some(parsed) = ProxyUrl::parse(trimmed) {
        return parsed.redacted_url();
    }
    if let Some((prefix, suffix)) = trimmed.rsplit_once('@') {
        let (scheme, creds) = match prefix.split_once("://") {
            Some((s, c)) => (format!("{s}://"), c),
            None => (String::new(), prefix),
        };
        return format!("{scheme}{}@{suffix}", format_redacted_auth(creds));
    }
    trimmed.to_owned()
}

/// Whether `raw` names a SOCKS5/SOCKS proxy URL (`socks5://`, `socks5h://`, `socks://`).
pub fn is_socks_proxy_url(raw: &str) -> bool {
    ProxyUrl::parse(raw)
        .is_some_and(|p| matches!(p.scheme.as_str(), "socks5" | "socks5h" | "socks"))
}

/// Whether `proxy` names an explicit proxy URL (neither empty/`None` nor `"direct"`).
pub fn is_explicit_proxy_url(proxy: Option<&str>) -> bool {
    proxy
        .and_then(normalize_proxy_url)
        .is_some_and(|u| u != "direct")
}

/// Proxy environment variables for an explicit proxy choice (`"direct"` or a proxy URL);
/// empty when `proxy` is `None` (follow default). Empty values on proxy keys mark variables
/// to remove from the child environment when `"direct"` is selected.
pub fn explicit_proxy_env(proxy: Option<&str>) -> Vec<(String, String)> {
    let Some(raw) = proxy.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if raw.eq_ignore_ascii_case("direct") {
        return vec![
            ("https_proxy".into(), String::new()),
            ("http_proxy".into(), String::new()),
            ("all_proxy".into(), String::new()),
            ("HTTPS_PROXY".into(), String::new()),
            ("HTTP_PROXY".into(), String::new()),
            ("ALL_PROXY".into(), String::new()),
            ("no_proxy".into(), "*".into()),
            ("NO_PROXY".into(), "*".into()),
        ];
    }
    let Some(url) = normalize_proxy_url(raw) else {
        return Vec::new();
    };
    vec![
        ("https_proxy".into(), url.clone()),
        ("http_proxy".into(), url.clone()),
        ("all_proxy".into(), url.clone()),
        ("HTTPS_PROXY".into(), url.clone()),
        ("HTTP_PROXY".into(), url.clone()),
        ("ALL_PROXY".into(), url),
        ("no_proxy".into(), LOCAL_BYPASS.into()),
        ("NO_PROXY".into(), LOCAL_BYPASS.into()),
    ]
}

/// Proxy environment variables for a child process: [`explicit_proxy_env`] when `proxy` is
/// set, else [`system_proxy_env`].
pub fn proxy_env_for(proxy: Option<&str>) -> Vec<(String, String)> {
    match proxy.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => explicit_proxy_env(Some(raw)),
        None => system_proxy_env(),
    }
}

/// Applies [`proxy_env_for`] to a `tokio::process::Command`, turning empty-value markers
/// into `env_remove`.
pub fn apply_proxy_env(cmd: &mut tokio::process::Command, proxy: Option<&str>) {
    for (key, value) in proxy_env_for(proxy) {
        if value.is_empty() {
            cmd.env_remove(key);
        } else {
            cmd.env(key, value);
        }
    }
}

/// Removes from `cmd` the routing, credential and config-directory variables it would
/// inherit from this process (`ANTHROPIC_*`, `CLAUDE_CONFIG_DIR`, `OPENAI_API_KEY`,
/// `CODEX_HOME`, `QODER_*`, … see [`crossagents_core::is_inherited_account_env_key`]). Call
/// it before the account's own environment is applied: that is set after, and wins.
pub fn strip_inherited_account_env(cmd: &mut Command) {
    for key in crossagents_core::inherited_account_env_keys() {
        cmd.env_remove(key);
    }
}

/// Applies `env` onto a [`tokio::process::Command`], turning empty proxy values (`"direct"`
/// sentinels) into `env_remove` so inherited Hub/shell proxy variables are cleared cleanly.
pub fn apply_env_with_proxy_overrides(cmd: &mut Command, env: &[(String, String)]) {
    for (key, value) in env {
        if is_proxy_env_key(key) && value.is_empty() {
            cmd.env_remove(key);
        } else {
            cmd.env(key, value);
        }
    }
}

pub(super) fn is_path_key(key: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case("PATH")
    } else {
        key == "PATH"
    }
}

/// Pure PATH builder: prepends `program`'s parent directory (so nvm/fnm/volta shims
/// resolve their sibling `node` binary first) and appends `extra` dirs without duplicates.
pub(super) fn merge_path_dirs(
    program: Option<&Path>,
    inherited: Option<&OsStr>,
    extra: &[PathBuf],
) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let same = |a: &Path, b: &Path| {
        if cfg!(windows) {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        } else {
            a == b
        }
    };
    let mut push_dir = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.iter().any(|have| same(have, &dir)) {
            dirs.push(dir);
        }
    };
    if let Some(parent) = program.and_then(Path::parent) {
        push_dir(parent.to_path_buf());
    }
    if let Some(raw) = inherited {
        for dir in std::env::split_paths(raw) {
            push_dir(dir);
        }
    }
    for dir in extra {
        push_dir(dir.clone());
    }
    std::env::join_paths(&dirs).unwrap_or_else(|_| inherited.unwrap_or_default().to_owned())
}

/// Builds a child `PATH` that keeps `program`'s directory first and includes
/// [`crate::locate::Machine::path_dirs`] (nvm, fnm, volta, bun, Homebrew, Windows registry).
pub fn augmented_path_for(program: Option<&Path>, inherited: Option<&OsStr>) -> OsString {
    let base = inherited
        .map(OsStr::to_os_string)
        .or_else(|| std::env::var_os("PATH"));
    let extra = crate::locate::Machine::default().path_dirs();
    merge_path_dirs(program, base.as_deref(), &extra)
}

/// The common user-tool directories a GUI-launched process's `PATH` may lack (`~/.cargo/bin`,
/// nvm, fnm, volta, Homebrew, …): the same list [`augmented_path_for`] appends, so a lookup
/// that falls back to it does not keep a second list.
pub fn common_tool_dirs() -> Vec<PathBuf> {
    std::env::split_paths(&augmented_path_for(None, Some(OsStr::new("")))).collect()
}

/// `inherited` with `program`'s directory appended when it is not in there yet. A program
/// found outside `PATH` (rustup's `cargo` runs `rustc` from its own directory) needs its
/// siblings to be reachable from the child's `PATH` too.
pub fn path_with_program_dir(inherited: Option<&OsStr>, program: &Path) -> OsString {
    let mut dirs: Vec<PathBuf> = inherited
        .map(|raw| std::env::split_paths(raw).collect())
        .unwrap_or_default();
    if let Some(parent) = program.parent().filter(|p| !p.as_os_str().is_empty())
        && !dirs.iter().any(|have| have == parent)
    {
        dirs.push(parent.to_path_buf());
    }
    std::env::join_paths(&dirs).unwrap_or_else(|_| inherited.unwrap_or_default().to_owned())
}

/// Sets a child command's `PATH` so GUI-launched processes find sibling runtimes (such as
/// `node` next to an nvm-installed CLI) even under minimal launchd/desktop `PATH`.
pub fn apply_cli_path(cmd: &mut Command, program: impl AsRef<Path>) {
    cmd.env("PATH", augmented_path_for(Some(program.as_ref()), None));
}

/// Like [`apply_cli_path`], preserving any explicit `PATH` override present in `env`.
pub fn apply_cli_path_with_env(
    cmd: &mut Command,
    program: impl AsRef<Path>,
    env: &[(String, String)],
) {
    let override_path = env
        .iter()
        .rev()
        .find(|(k, _)| is_path_key(k))
        .map(|(_, v)| OsStr::new(v.as_str()));
    cmd.env(
        "PATH",
        augmented_path_for(Some(program.as_ref()), override_path),
    );
}

/// Ensures `env` carries an augmented `PATH` for `program` while preserving any explicit `PATH`.
pub fn ensure_cli_path_in_env(env: &mut Vec<(String, String)>, program: &Path) {
    let existing = env
        .iter()
        .rev()
        .find(|(k, _)| is_path_key(k))
        .map(|(_, v)| OsString::from(v));
    let merged = augmented_path_for(Some(program), existing.as_deref());
    env.retain(|(k, _)| !is_path_key(k));
    env.push(("PATH".to_owned(), merged.to_string_lossy().into_owned()));
}

/// Whether `key` is one of the proxy environment variables a `"direct"` override clears.
pub fn is_proxy_env_key(key: &str) -> bool {
    matches!(
        key,
        "HTTPS_PROXY" | "HTTP_PROXY" | "ALL_PROXY" | "https_proxy" | "http_proxy" | "all_proxy"
    )
}

/// Whether the hub's own environment already names a proxy for the children to inherit.
fn names_a_proxy() -> bool {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
}

/// Addresses that never go through a proxy: agents talk to the hub on loopback.
pub(super) const LOCAL_BYPASS: &str = "localhost,127.0.0.1,::1";

/// `NO_PROXY` for a child: [`LOCAL_BYPASS`], kept alongside whatever the hub was given.
/// The key keeps the case the hub's environment used, so a client that reads only one of
/// `NO_PROXY` / `no_proxy` still sees the merged value.
pub(super) fn no_proxy_env() -> Vec<(String, String)> {
    let inherited = ["NO_PROXY", "no_proxy"].iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| (*key, value))
    });
    match inherited {
        Some((key, value)) => vec![(key.to_owned(), no_proxy_value(Some(&value)))],
        None => vec![("NO_PROXY".to_owned(), no_proxy_value(None))],
    }
}

/// Sets both `no_proxy` and `NO_PROXY` so child processes reading either case see [`LOCAL_BYPASS`].
fn no_proxy_env_both() -> Vec<(String, String)> {
    let inherited = ["NO_PROXY", "no_proxy"].iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .filter(|value| !value.is_empty())
    });
    let merged = no_proxy_value(inherited.as_deref());
    vec![("no_proxy".to_owned(), merged.clone()), ("NO_PROXY".to_owned(), merged)]
}

pub(super) fn no_proxy_value(inherited: Option<&str>) -> String {
    let Some(inherited) = inherited.map(str::trim).filter(|s| !s.is_empty()) else {
        return LOCAL_BYPASS.to_owned();
    };
    if inherited == "*" {
        return "*".to_owned();
    }
    let has_entry = |needle: &str| {
        inherited
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(needle))
    };
    let mut extras = Vec::new();
    for entry in ["localhost", "127.0.0.1", "::1"] {
        if !has_entry(entry) {
            extras.push(entry);
        }
    }
    if extras.is_empty() {
        inherited.to_owned()
    } else {
        format!("{},{inherited}", extras.join(","))
    }
}
/// `env` without the hub-internal [`crossagents_core::EGRESS_ENV`] entries.
///
/// The hub passes an account's egress policy to drivers in that variable; it is not meant
/// for the vendor CLI, so every path that hands `env` to a process strips it here.
pub fn without_internal_env(env: &[(String, String)]) -> Vec<(String, String)> {
    env.iter()
        .filter(|(key, _)| !key.eq_ignore_ascii_case(crossagents_core::EGRESS_ENV))
        .cloned()
        .collect()
}
/// The proxy a vendor CLI would use: `env` first, then the hub's own `HTTPS_PROXY` /
/// `ALL_PROXY` (children inherit them), then the system proxy. `None` when traffic goes out
/// directly.
pub(super) fn effective_proxy(overrides: &[(String, String)]) -> Option<ProxyUrl> {
    const PROXY_KEYS: [&str; 6] = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];

    if overrides
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case("NO_PROXY"))
        .is_some_and(|(_, value)| value.trim() == "*")
    {
        return None;
    }

    let last_override = |key: &str| -> Option<&str> {
        overrides
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.trim())
    };
    let mut saw_override_key = false;
    let mut any_non_empty_override = false;
    for key in PROXY_KEYS {
        if let Some(val) = last_override(key) {
            saw_override_key = true;
            if !val.is_empty() {
                any_non_empty_override = true;
                break;
            }
        }
    }
    if saw_override_key && !any_non_empty_override {
        return None;
    }
    if let Some(raw) = PROXY_KEYS
        .iter()
        .find_map(|key| last_override(key).filter(|val| !val.is_empty()))
    {
        return ProxyUrl::parse(raw);
    }
    if let Some(raw) = PROXY_KEYS
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.trim().is_empty()))
    {
        return ProxyUrl::parse(&raw);
    }
    ProxyUrl::parse(system_proxy().as_deref()?)
}

/// The same proxy selected for the vendor preflight, for an optional egress lookup.
pub fn effective_proxy_url(overrides: &[(String, String)]) -> Option<String> {
    effective_proxy(overrides).map(|proxy| proxy.url)
}
pub(super) fn format_redacted_auth(creds: &str) -> String {
    match creds.split_once(':') {
        Some((user, _)) => format!("{user}:***"),
        None => "***".to_owned(),
    }
}

/// A proxy URL as the CLIs are given it, split up so it can be probed.
#[derive(Debug)]
pub(crate) struct ProxyUrl {
    /// Canonical URL (`<scheme>://[user:pass@]<host>:<port>`).
    pub(crate) url: String,
    /// Lowercased: `http` can be asked to `CONNECT`, the others need their own handshake.
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Optional `user:pass` credentials.
    pub(crate) auth: Option<String>,
}

fn parse_proxy_host_port(host_port: &str, default_port: u16) -> Option<(String, u16)> {
    if host_port.is_empty() || host_port.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let (host, port) = match host_port.strip_prefix('[') {
        // `[::1]:7890`
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
                None if after.is_empty() => default_port,
                None => return None,
            };
            (host.to_owned(), port)
        }
        None => {
            if host_port.matches(':').count() > 1 {
                return None;
            }
            match host_port.rsplit_once(':') {
                Some((host, port)) => {
                    let parsed = port.parse::<u16>().ok().filter(|p| *p > 0)?;
                    (host.to_owned(), parsed)
                }
                None => (host_port.to_owned(), default_port),
            }
        }
    };
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some((host, port))
}

impl ProxyUrl {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() || raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return None;
        }
        let (scheme, rest) = raw.split_once("://").unwrap_or(("http", raw));
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(
            scheme.as_str(),
            "http" | "https" | "socks" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) {
            return None;
        }
        let default_port = match scheme.as_str() {
            "https" => 443,
            "socks" | "socks4" | "socks4a" | "socks5" | "socks5h" => 1080,
            _ => 80,
        };
        let (auth, host, port) = if let Some((creds, after_at)) = rest.rsplit_once('@') {
            let hp = after_at.split(['/', '?', '#']).next()?;
            if let Some((h, p)) = parse_proxy_host_port(hp, default_port) {
                let creds = (!creds.is_empty()).then(|| creds.to_owned());
                (creds, h, p)
            } else {
                // Only valid without auth if no `/` / `?` / `#` precedes `@` in authority.
                let authority = rest.split(['/', '?', '#']).next()?;
                if authority.contains('@') {
                    return None;
                }
                let (h, p) = parse_proxy_host_port(authority, default_port)?;
                (None, h, p)
            }
        } else {
            let authority = rest.split(['/', '?', '#']).next()?;
            let (h, p) = parse_proxy_host_port(authority, default_port)?;
            (None, h, p)
        };
        let host_part = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        let url = match &auth {
            Some(creds) => format!("{scheme}://{creds}@{host_part}:{port}"),
            None => format!("{scheme}://{host_part}:{port}"),
        };
        Some(Self {
            url,
            scheme,
            host,
            port,
            auth,
        })
    }

    pub(crate) fn redacted_url(&self) -> String {
        let host_part = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match &self.auth {
            Some(creds) => format!(
                "{}://{}@{host_part}:{}",
                self.scheme,
                format_redacted_auth(creds),
                self.port
            ),
            None => format!("{}://{host_part}:{}", self.scheme, self.port),
        }
    }
}

/// How long the Windows system proxy is trusted before the registry is read again: someone
/// switching nodes while the hub runs is picked up without restarting it.
const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(45);

type CachedSystemProxy = Option<(std::time::Instant, Option<String>)>;
/// The Windows system proxy, cached for [`SYSTEM_PROXY_TTL`] with when it was read.
static SYSTEM_PROXY: std::sync::LazyLock<std::sync::Mutex<CachedSystemProxy>> =
    std::sync::LazyLock::new(Default::default);

/// `ProxyServer` from the user's Internet Settings when `ProxyEnable` is on, as a URL, read
/// at most every [`SYSTEM_PROXY_TTL`].
fn system_proxy() -> Option<String> {
    let now = std::time::Instant::now();
    {
        let cached = SYSTEM_PROXY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((read_at, value)) = cached.as_ref()
            && now.duration_since(*read_at) < SYSTEM_PROXY_TTL
        {
            return value.clone();
        }
    }
    let value = windows_proxy().or_else(macos_proxy);
    *SYSTEM_PROXY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((now, value.clone()));
    value
}

/// System proxy URL from macOS `scutil --proxy` (HTTPS → HTTP → SOCKS).
fn macos_proxy() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = std::process::Command::new("scutil")
        .arg("--proxy")
        .no_window()
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_macos_scutil_proxy(&String::from_utf8_lossy(&output.stdout))
}

pub(super) fn parse_macos_scutil_proxy(scutil: &str) -> Option<String> {
    let get = |key: &str| -> Option<String> {
        scutil.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            (k.trim() == key).then(|| v.trim().to_owned())
        })
    };
    for (en, host, port, scheme) in [
        ("HTTPSEnable", "HTTPSProxy", "HTTPSPort", "http"),
        ("HTTPEnable", "HTTPProxy", "HTTPPort", "http"),
        ("SOCKSEnable", "SOCKSProxy", "SOCKSPort", "socks5"),
    ] {
        if get(en).as_deref() == Some("1")
            && let (Some(h), Some(p)) = (get(host), get(port))
            && !h.is_empty()
            && !p.is_empty()
        {
            let formatted_host = if h.contains(':') && !h.starts_with('[') {
                format!("[{h}]")
            } else {
                h
            };
            return Some(format!("{scheme}://{formatted_host}:{p}"));
        }
    }
    None
}

/// `ProxyServer` from the user's Internet Settings when `ProxyEnable` is on, as a URL.
fn windows_proxy() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let output = std::process::Command::new("reg")
        .no_window()
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ])
        .output()
        .ok()?;
    parse_proxy_settings(&String::from_utf8_lossy(&output.stdout))
}

pub(super) fn parse_proxy_settings(reg: &str) -> Option<String> {
    let value = |name: &str| {
        reg.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next()? == name).then(|| parts.nth(1).map(str::to_owned))?
        })
    };
    if value("ProxyEnable")? != "0x1" {
        return None;
    }
    let server = value("ProxyServer")?;
    // Either `host:port` for every protocol or `http=host:port;https=host:port;socks=host:port`.
    let address = if server.contains('=') {
        let by_scheme = |scheme: &str| {
            server.split(';').find_map(|part| {
                let (s, addr) = part.split_once('=')?;
                (s.trim().eq_ignore_ascii_case(scheme))
                    .then(|| addr.trim().to_owned())
                    .filter(|a| !a.is_empty())
            })
        };
        if let Some(addr) = by_scheme("https").or_else(|| by_scheme("http")) {
            addr
        } else {
            let socks = by_scheme("socks")?;
            return Some(if socks.contains("://") {
                socks
            } else {
                format!("socks5://{socks}")
            });
        }
    } else {
        server
    };
    Some(if address.contains("://") {
        address
    } else {
        format!("http://{address}")
    })
}
