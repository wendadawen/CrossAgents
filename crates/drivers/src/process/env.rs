//! Environment, `PATH`, and proxy configuration helpers for child processes.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crossagents_core::EgressPolicy;
use tokio::process::Command;

pub(crate) use super::proxy_url::ProxyUrl;
use super::proxy_url::{format_redacted_auth, system_proxy};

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
pub(crate) fn system_proxy_env_for(env: &[(String, String)]) -> Vec<(String, String)> {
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
    let mut env = Vec::with_capacity(PROXY_ENV_KEYS.len() + 2);
    for key in PROXY_ENV_KEYS {
        env.push((key.to_owned(), proxy.clone()));
    }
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

pub(super) fn strip_account_env_among(
    cmd: &mut Command,
    names: impl IntoIterator<Item = String>,
) {
    for key in crossagents_core::account_env_keys_among(names) {
        cmd.env_remove(key);
    }
}

/// Removes from `cmd` the routing, credential and config-directory variables it would
/// inherit from this process (`ANTHROPIC_*`, `CLAUDE_CONFIG_DIR`, `OPENAI_API_KEY`,
/// `CODEX_HOME`, `QODER_*`, … see [`crossagents_core::is_inherited_account_env_key`]). Call
/// it before the account's own environment is applied: that is set after, and wins.
pub fn strip_inherited_account_env(cmd: &mut Command) {
    strip_account_env_among(
        cmd,
        std::env::vars_os().filter_map(|(key, _)| key.into_string().ok()),
    );
}

/// Applies `env` onto a [`tokio::process::Command`], turning empty proxy values (`"direct"`
/// sentinels) into `env_remove` so inherited Hub/shell proxy variables are cleared cleanly.
pub(crate) fn apply_env_with_proxy_overrides(cmd: &mut Command, env: &[(String, String)]) {
    for (key, value) in env {
        if is_proxy_env_key(key) && value.trim().is_empty() {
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

fn same_path_dir_with(a: &Path, b: &Path, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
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
    let mut push_dir = |dir: PathBuf| {
        if !dir.as_os_str().is_empty()
            && !dirs
                .iter()
                .any(|have| same_path_dir_with(have, &dir, cfg!(windows)))
        {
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
pub(crate) fn augmented_path_for(program: Option<&Path>, inherited: Option<&OsStr>) -> OsString {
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
    path_with_program_dir_with(inherited, program, cfg!(windows))
}

pub(super) fn path_with_program_dir_with(
    inherited: Option<&OsStr>,
    program: &Path,
    case_insensitive: bool,
) -> OsString {
    let mut dirs: Vec<PathBuf> = inherited
        .map(|raw| std::env::split_paths(raw).collect())
        .unwrap_or_default();
    if let Some(parent) = program.parent().filter(|p| !p.as_os_str().is_empty())
        && !dirs
            .iter()
            .any(|have| same_path_dir_with(have, parent, case_insensitive))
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
pub(crate) fn ensure_cli_path_in_env(env: &mut Vec<(String, String)>, program: &Path) {
    let existing = env
        .iter()
        .rev()
        .find(|(k, _)| is_path_key(k))
        .map(|(_, v)| OsString::from(v));
    let merged = augmented_path_for(Some(program), existing.as_deref());
    env.retain(|(k, _)| !is_path_key(k));
    env.push(("PATH".to_owned(), merged.to_string_lossy().into_owned()));
}

const PROXY_CANONICAL_KEYS: [&str; 3] = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"];
const PROXY_ENV_KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// Whether `key` is one of the proxy environment variables a `"direct"` override clears.
pub fn is_proxy_env_key(key: &str) -> bool {
    PROXY_CANONICAL_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

fn last_proxy_override<'a>(env: &'a [(String, String)], canonical_key: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case(canonical_key))
        .map(|(_, value)| value.trim())
}

fn is_direct_proxy_override(env: &[(String, String)]) -> bool {
    if env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY"))
        .is_some_and(|(_, val)| val.trim() == "*")
    {
        return true;
    }
    let mut saw = false;
    let mut non_empty = false;
    for key in PROXY_CANONICAL_KEYS {
        if let Some(val) = last_proxy_override(env, key) {
            saw = true;
            if !val.is_empty() {
                non_empty = true;
                break;
            }
        }
    }
    saw && !non_empty
}

/// Normalizes explicit direct-proxy markers (`NO_PROXY=*` or every present proxy override's
/// last value being empty, case-insensitively) so inherited/child proxy variables are cleared
/// regardless of key casing and `NO_PROXY`/`no_proxy` are set to `"*"`.
pub(crate) fn normalize_direct_proxy_env(
    env: &mut Vec<(String, String)>,
    env_remove: &mut Vec<String>,
) {
    if !is_direct_proxy_override(env) {
        return;
    }
    let mut push_remove = |key: String| {
        if !env_remove.contains(&key) {
            env_remove.push(key);
        }
    };
    for (key, _) in env.iter() {
        if is_proxy_env_key(key) {
            push_remove(key.clone());
        }
    }
    for (key, _) in std::env::vars_os() {
        if let Some(key) = key.to_str()
            && is_proxy_env_key(key)
        {
            push_remove(key.to_owned());
        }
    }
    for key in PROXY_ENV_KEYS {
        push_remove(key.to_owned());
    }
    env.retain(|(key, _)| !is_proxy_env_key(key) && !key.eq_ignore_ascii_case("NO_PROXY"));
    env.push(("no_proxy".to_owned(), "*".to_owned()));
    env.push(("NO_PROXY".to_owned(), "*".to_owned()));
}

/// Whether the hub's own environment already names a proxy for the children to inherit.
fn names_a_proxy() -> bool {
    PROXY_ENV_KEYS
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
}

/// Addresses that never go through a proxy: agents talk to the hub on loopback.
pub(super) const LOCAL_BYPASS: &str = "localhost,127.0.0.1,::1";

/// `NO_PROXY` for a child: [`LOCAL_BYPASS`], kept alongside whatever the hub was given.
/// The key keeps the case the hub's environment used, so a client that reads only one of
/// `NO_PROXY` / `no_proxy` still sees the merged value.
pub(super) fn no_proxy_env() -> (&'static str, String) {
    let inherited = ["NO_PROXY", "no_proxy"].iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| (*key, value))
    });
    match inherited {
        Some((key, value)) => (key, no_proxy_value(Some(&value))),
        None => ("NO_PROXY", no_proxy_value(None)),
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
    if is_direct_proxy_override(overrides) {
        return None;
    }
    if let Some(raw) = PROXY_CANONICAL_KEYS
        .iter()
        .find_map(|key| last_proxy_override(overrides, key).filter(|val| !val.is_empty()))
    {
        return ProxyUrl::parse(raw);
    }
    if let Some(raw) = PROXY_ENV_KEYS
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

/// Resolves the effective [`EgressPolicy`] for a driver session or probe from its
/// environment (`CROSSAGENTS_EGRESS_POLICY`), an optional account override, and whether
/// a proxy is configured for `env`.
pub(crate) fn resolve_egress(
    env: &[(String, String)],
    account_egress: Option<EgressPolicy>,
    provider: &str,
) -> EgressPolicy {
    if let Some(policy) = EgressPolicy::from_env(env).or(account_egress) {
        return policy;
    }
    if effective_proxy_url(env).is_some() {
        EgressPolicy::default_for_provider(provider)
    } else {
        EgressPolicy::AllowDirect
    }
}
// `ProxyUrl`, system proxy readers, and redaction helpers live in `proxy_url.rs`.
