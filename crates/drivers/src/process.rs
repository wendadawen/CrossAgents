//! Child-process helpers shared by the drivers.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crossagents_core::CoreError;
use crossagents_core::EgressPolicy;
use crossagents_core::process::NoWindow;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::sync::Mutex;

const STDERR_TAIL: usize = 40;

/// The last lines an agent wrote to stderr, for error reports.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    /// Collects `stderr` in the background.
    pub fn spawn(stderr: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Self {
        let tail = Self::default();
        let this = tail.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                this.push(line).await;
            }
        });
        tail
    }

    /// Records one line the agent wrote to stderr.
    pub async fn push(&self, line: String) {
        tracing::debug!(target: "crossagents::agent_stderr", "{line}");
        let mut lines = self.0.lock().await;
        if lines.len() == STDERR_TAIL {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// Joined lines captured so far.
    pub async fn text(&self) -> String {
        let lines: Vec<String> = self.0.lock().await.iter().cloned().collect();
        lines.join("\n")
    }

    /// `"<what>"`, or `"<what>:\n<tail>"` when stderr said something.
    pub async fn describe(&self, what: &str) -> String {
        let lines: Vec<String> = self.0.lock().await.iter().cloned().collect();
        if lines.is_empty() {
            what.to_owned()
        } else {
            format!("{what}:\n{}", lines.join("\n"))
        }
    }
}

/// On Windows a bare program name does not find `npx.cmd` and friends; search `PATH`
/// (and the registry `PATH`, for CLIs installed after the hub started).
pub fn resolve_program(program: &str) -> PathBuf {
    let path = PathBuf::from(program);
    if !cfg!(windows) || path.extension().is_some() || path.components().count() > 1 {
        return path;
    }
    if let Some(dirs) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&dirs) {
            for ext in ["exe", "cmd", "bat"] {
                let candidate = dir.join(program).with_extension(ext);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    let dirs = crate::locate::Machine::default().path_dirs();
    let candidate = find_in_path_in(program, Some(&dirs));
    if candidate.is_file() {
        return candidate;
    }
    path
}

/// `program` as found on `PATH` (with the Windows executable extensions), else as given.
pub fn find_in_path(program: &str) -> PathBuf {
    find_in_path_in(program, None)
}

/// [`find_in_path`], looking in `dirs` instead of this process's `PATH` when one is given
/// (tests run in parallel and must not touch the real environment).
pub fn find_in_path_in(program: &str, dirs: Option<&[PathBuf]>) -> PathBuf {
    let path = PathBuf::from(program);
    if path.components().count() > 1 {
        return path;
    }
    let inherited;
    let dirs: &[PathBuf] = match dirs {
        Some(dirs) => dirs,
        None => {
            let Some(value) = std::env::var_os("PATH") else {
                return path;
            };
            inherited = std::env::split_paths(&value).collect::<Vec<_>>();
            &inherited
        }
    };
    let exts: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    for dir in dirs {
        for ext in exts {
            let candidate = if ext.is_empty() {
                dir.join(program)
            } else {
                dir.join(program).with_extension(ext)
            };
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    path
}

#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    hide_node_child_windows(command);
}

#[cfg(not(windows))]
pub fn hide_console(_: &mut Command) {}

/// Node-based vendor CLIs (`codebuddy`, `cursor-agent`, etc.) call `child_process.exec` /
/// `execFile` / `spawnSync` internally without `windowsHide: true` (e.g. `reg query` for
/// `MachineGuid` / `ProxyEnable` / `CodePage`, `cscript`, `git rev-parse`). When the parent
/// process runs without a console (`DETACHED_PROCESS`) or inside a wrapper tree, Windows
/// allocates a visible console window (`conhost.exe`) for each of those grandchildren.
///
/// Preloading a tiny script via `NODE_OPTIONS` defaults `windowsHide` to `true` across
/// `child_process` so grandchildren stay hidden too.
#[cfg(windows)]
fn hide_node_child_windows(command: &mut Command) {
    let Some(script) = node_windows_hide_script() else {
        return;
    };
    let flag = format!("--require={}", script.display());
    let existing = command
        .as_std()
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("NODE_OPTIONS"))
        .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .or_else(|| std::env::var("NODE_OPTIONS").ok());
    let value = match existing {
        Some(cur) if cur.contains(&flag) => cur,
        Some(cur) if !cur.trim().is_empty() => format!("{cur} {flag}"),
        _ => flag,
    };
    command.env("NODE_OPTIONS", value);
}

#[cfg(windows)]
fn node_windows_hide_script() -> Option<&'static PathBuf> {
    static SCRIPT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            const SOURCE: &str = r#"try {
  const cp = require("node:child_process");
  const patch = (fn) => function (...args) {
    for (let i = 1; i < args.length; i++) {
      const a = args[i];
      if (a && typeof a === "object" && !Array.isArray(a) && !(a instanceof Date)) {
        if (a.windowsHide === undefined) args[i] = { ...a, windowsHide: true };
        return fn.apply(this, args);
      }
    }
    if (typeof args[args.length - 1] === "function") {
      args.splice(args.length - 1, 0, { windowsHide: true });
    } else {
      args.push({ windowsHide: true });
    }
    return fn.apply(this, args);
  };
  for (const k of ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork"]) {
    if (typeof cp[k] === "function") cp[k] = patch(cp[k]);
  }
} catch {}
"#;
            let path = std::env::temp_dir().join("crossagents-windows-hide.cjs");
            if std::fs::read_to_string(&path).ok().as_deref() != Some(SOURCE) {
                std::fs::write(&path, SOURCE).ok()?;
            }
            // `--require` rejects paths with spaces inside `NODE_OPTIONS`, and `temp_dir`
            // lives under `%USERPROFILE%`. If the path has spaces, skip rather than break
            // `node` startup.
            (!path.to_string_lossy().contains(' ')).then_some(path)
        })
        .as_ref()
}

/// Windows children inherit every inheritable handle of their parent, not just the ones
/// given as their stdio, and this process's own stdin, stdout and stderr are inheritable
/// when it was started with them. A long-lived child (the hub started by `hub start`, a
/// runtime host started by the hub) would then hold this process's output open: whoever
/// reads it (`hub run | tee`, a GUI, `$(crossagents hub start)`) sees no end until that
/// child exits, long after this process did.
///
/// Clears the inherit flag on this process's std handles, once. Children started with
/// [`std::process::Stdio::inherit`] still get them: the standard library duplicates the
/// handles it passes. Does nothing elsewhere: Unix descriptors are close-on-exec and a
/// child's 0, 1 and 2 are the ones it was given.
pub fn stop_inheriting_std_handles() {
    #[cfg(windows)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(windows_no_inherit);
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_no_inherit() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on handles owned by this process; failures (no such
        // handle, a console pseudo handle) are harmless and ignored.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() && handle as isize != -1 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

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
fn loopback_no_proxy_env_both() -> Vec<(String, String)> {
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

fn is_path_key(key: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case("PATH")
    } else {
        key == "PATH"
    }
}

/// Pure PATH builder: prepends `program`'s parent directory (so nvm/fnm/volta shims
/// resolve their sibling `node` binary first) and appends `extra` dirs without duplicates.
fn merge_path_dirs(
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
const LOCAL_BYPASS: &str = "localhost,127.0.0.1,::1";

/// `NO_PROXY` for a child: [`LOCAL_BYPASS`], kept alongside whatever the hub was given.
/// The key keeps the case the hub's environment used, so a client that reads only one of
/// `NO_PROXY` / `no_proxy` still sees the merged value.
fn no_proxy_env() -> Vec<(String, String)> {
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

fn no_proxy_value(inherited: Option<&str>) -> String {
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

/// How long a proxy gets to accept a connection before it counts as down.
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the proxy gets to carry a TLS handshake to the vendor's API.
///
/// Generous on purpose: a working node took 6.6s for one API host on this machine. The
/// check only separates "the tunnel carries bytes" from "it carries none", so waiting is
/// cheaper than calling a working proxy dead.
const REACH_TIMEOUT: Duration = Duration::from_secs(10);

/// How much of the proxy's `CONNECT` answer is read before giving up on it.
const CONNECT_ANSWER_LIMIT: usize = 8 * 1024;

/// Fails when the proxy a vendor CLI would be pointed at cannot carry the CLI's traffic.
///
/// A CLI started against a dead proxy runs fine and then cannot reach its API: the turn
/// stalls, or fails much later with something that never mentions the proxy. A connection
/// test at launch is the check that is unambiguous — a refused port is a dead proxy,
/// whatever the CLI would have made of it.
///
/// An open port is not enough on its own: a proxy can accept `CONNECT`, answer `200
/// Connection established`, and still carry nothing because its route to that one host is
/// dead. The CLI then fails minutes into a turn with a TLS error that names no proxy (seen:
/// a rule that sent the vendor's API through a node that could not reach it). `reach` is
/// the host the CLI has to get to, which [`reach_through`] checks with a real handshake;
/// `None` when the caller cannot name it, and only the port is checked.
///
/// `env` is what the caller adds to the CLI's environment after [`system_proxy_env`]: if it
/// names a proxy, that is the one the CLI ends up using.
///
/// `policy` decides what happens when the proxy is up but its route to `reach` is dead
/// (docs/ACCOUNT-RISK.md):
///
/// * [`EgressPolicy::ProxyOnly`] fails with an error that names the host and the policy to
///   change. No direct connection is attempted, so the vendor never sees this machine's
///   own address instead of the proxy node, and nothing is added to [`DIRECT_HOSTS`] — the
///   fast path that would send a later launch straight out does not apply either. The
///   account's login is what the proxy is there to protect; a session that cannot use the
///   proxy is a session that does not run.
/// * [`EgressPolicy::AllowDirect`] keeps the old behaviour byte for byte: a host that
///   answers directly is exempted from the proxy for this launch, the returned variables
///   go into the CLI's environment last, and that host is remembered in [`DIRECT_HOSTS`]
///   for [`DIRECT_TTL`] so later launches skip the wait. This is the right choice for a
///   vendor or gateway that is reachable without the proxy anyway, where a direct
///   connection exposes nothing extra.
pub async fn check_proxy(
    env: &[(String, String)],
    reach: Option<&str>,
    policy: EgressPolicy,
) -> Result<Vec<(String, String)>, CoreError> {
    let Some(proxy) = require_proxy(effective_proxy(env), policy)? else {
        return Ok(Vec::new());
    };
    probe(&proxy).await?;
    let Some(host) = reach.filter(|h| {
        !is_loopback_host(h)
            && matches!(
                proxy.scheme.as_str(),
                "http" | "socks5" | "socks5h" | "socks"
            )
    }) else {
        return Ok(Vec::new());
    };
    if policy == EgressPolicy::AllowDirect && goes_direct(host) {
        return Ok(bypass_env(env, host));
    }
    let Err(err) = reach_through(&proxy, host).await else {
        return Ok(Vec::new());
    };
    if policy == EgressPolicy::ProxyOnly {
        return Err(CoreError::Agent(format!(
            "to protect this account, refusing to reach {host} over a bare-IP direct \
             connection: the proxy {} is up but cannot carry the traffic ({err}) — fix the \
             proxy node, or set the account's egress policy to allow_direct",
            proxy.redacted_url()
        )));
    }
    if reach_directly(host).await {
        DIRECT_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_owned(), std::time::Instant::now());
        return Ok(bypass_env(env, host));
    }
    Err(err)
}

fn require_proxy(
    proxy: Option<ProxyUrl>,
    policy: EgressPolicy,
) -> Result<Option<ProxyUrl>, CoreError> {
    if proxy.is_none() && policy == EgressPolicy::ProxyOnly {
        return Err(CoreError::Agent(
            "to protect this account, refusing a bare-IP direct connection: no proxy is configured — configure HTTPS_PROXY or a system proxy, or set [accounts.egress_by_account] for this account to allow_direct".to_owned(),
        ));
    }
    Ok(proxy)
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

/// Hosts the proxy could not reach but a direct connection could, with when that was
/// found: later launches go direct at once instead of waiting out [`REACH_TIMEOUT`] again.
static DIRECT_HOSTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

/// How long a host found reachable only directly keeps skipping the proxy check: the proxy
/// may be fixed (a rule added, a node switched) in the meantime.
const DIRECT_TTL: Duration = Duration::from_secs(10 * 60);

fn goes_direct(host: &str) -> bool {
    DIRECT_HOSTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(host)
        .is_some_and(|found| found.elapsed() < DIRECT_TTL)
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost")
        || trimmed.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `NO_PROXY` for a CLI that has to reach `host` directly: what it would have had anyway
/// (the caller's own value first, else the hub's merged with loopback), plus the host's
/// domain, so its sibling hosts (`api.` next to `www.`) go direct as well.
fn bypass_env(overrides: &[(String, String)], host: &str) -> Vec<(String, String)> {
    let domain = host.strip_prefix("www.").unwrap_or(host);
    let own = overrides
        .iter()
        .rev()
        .find(|(key, value)| key.eq_ignore_ascii_case("NO_PROXY") && !value.is_empty())
        .map(|(_, value)| value.clone());
    let base = own.unwrap_or_else(|| {
        no_proxy_env()
            .into_iter()
            .next()
            .expect("no_proxy_env names one variable")
            .1
    });
    let updated = if base.split(',').any(|entry| entry.trim() == domain) {
        base
    } else {
        format!("{base},{domain}")
    };
    vec![
        ("NO_PROXY".to_owned(), updated.clone()),
        ("no_proxy".to_owned(), updated),
    ]
}

/// Whether `host` answers a TLS hello on port 443 without any proxy.
async fn reach_directly(host: &str) -> bool {
    let Ok(Ok(mut stream)) =
        tokio::time::timeout(PROXY_CONNECT_TIMEOUT, TcpStream::connect((host, 443))).await
    else {
        return false;
    };
    if stream.write_all(&client_hello(host)).await.is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    matches!(
        tokio::time::timeout(REACH_TIMEOUT, stream.read(&mut byte)).await,
        Ok(Ok(n)) if n > 0
    )
}

/// The proxy a vendor CLI would use: `env` first, then the hub's own `HTTPS_PROXY` /
/// `ALL_PROXY` (children inherit them), then the system proxy. `None` when traffic goes out
/// directly.
fn effective_proxy(overrides: &[(String, String)]) -> Option<ProxyUrl> {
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

fn percent_decode(raw: &str) -> Vec<u8> {
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub(crate) fn proxy_auth_header(auth: Option<&str>) -> String {
    let Some(creds) = auth.filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let decoded = match creds.split_once(':') {
        Some((user, pass)) => {
            let mut buf = percent_decode(user);
            buf.push(b':');
            buf.extend_from_slice(&percent_decode(pass));
            buf
        }
        None => percent_decode(creds),
    };
    let encoded = STANDARD.encode(&decoded);
    format!("Proxy-Authorization: Basic {encoded}\r\n")
}

/// Performs a SOCKS5 greeting (supporting no-auth and RFC 1929 username/password auth)
/// and opens a `CONNECT` tunnel to `target_host:target_port`.
pub(crate) async fn socks5_connect(
    stream: &mut TcpStream,
    auth: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<(), String> {
    let creds = match auth.filter(|s| !s.is_empty()) {
        Some(raw) => {
            let (user, pass) = raw.split_once(':').unwrap_or((raw, ""));
            let user = percent_decode(user);
            let pass = percent_decode(pass);
            if user.len() > 255 || pass.len() > 255 {
                return Err("SOCKS5 username/password exceeds 255 bytes".to_owned());
            }
            Some((user, pass))
        }
        None => None,
    };
    if creds.is_some() {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| e.to_string())?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|e| e.to_string())?;
    if reply[0] != 0x05 {
        return Err(format!("unexpected SOCKS version {}", reply[0]));
    }
    match reply[1] {
        0x00 => {}
        0x02 => {
            let Some((user, pass)) = creds else {
                return Err("SOCKS5 proxy requested username/password authentication".to_owned());
            };
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len() as u8);
            auth_req.extend_from_slice(&user);
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(&pass);
            stream
                .write_all(&auth_req)
                .await
                .map_err(|e| e.to_string())?;
            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|e| e.to_string())?;
            if auth_reply[1] != 0x00 {
                return Err("SOCKS5 proxy authentication failed".to_owned());
            }
        }
        other => return Err(format!("SOCKS5 proxy refused auth method 0x{other:02x}")),
    }
    let req = match target_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(v4)) => {
            let mut buf = Vec::with_capacity(10);
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x01]);
            buf.extend_from_slice(&v4.octets());
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            let mut buf = Vec::with_capacity(22);
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x04]);
            buf.extend_from_slice(&v6.octets());
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
        Err(_) => {
            let host_bytes = target_host.as_bytes();
            if host_bytes.len() > 255 {
                return Err("target hostname exceeds 255 bytes".to_owned());
            }
            let mut buf = Vec::with_capacity(7 + host_bytes.len());
            buf.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
            buf.extend_from_slice(host_bytes);
            buf.extend_from_slice(&target_port.to_be_bytes());
            buf
        }
    };
    stream.write_all(&req).await.map_err(|e| e.to_string())?;
    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| e.to_string())?;
    if head[1] != 0x00 {
        return Err(format!("SOCKS5 CONNECT failed with status 0x{:02x}", head[1]));
    }
    let skip = match head[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| e.to_string())?;
            usize::from(len[0]) + 2
        }
        _ => return Err(format!("SOCKS5 invalid address type 0x{:02x}", head[3])),
    };
    let mut addr_buf = vec![0u8; skip];
    stream
        .read_exact(&mut addr_buf)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

const ECHO_TIMEOUT: Duration = Duration::from_secs(6);

fn parse_http_echo_authority(authority: &str) -> Option<(&str, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
            None if after.is_empty() => 80u16,
            None => return None,
        };
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => (!h.is_empty()).then_some((h, p.parse::<u16>().ok().filter(|p| *p > 0)?)),
        None => (!authority.is_empty()).then_some((authority, 80u16)),
    }
}

/// Read an explicitly configured `http://` echo URL through the selected HTTP or SOCKS5 proxy.
/// Refuses `"direct"`, unsupported schemes, timeouts and malformed replies (returns `None`).
pub async fn proxy_echo(url: &str, proxy_url: &str) -> Option<String> {
    let trimmed = proxy_url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("direct") {
        return None;
    }
    candidate_echo(url, Some(trimmed)).await
}

/// Reads an `http://` URL either directly (`proxy_url == None` or `"direct"`) or through an
/// HTTP / SOCKS5 proxy, for egress candidate discovery and fingerprinting.
pub async fn candidate_echo(url: &str, proxy_url: Option<&str>) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') || url.contains(['\r', '\n', '#']) {
        return None;
    }
    let (target_host, target_port) = parse_http_echo_authority(authority)?;
    match proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        None => direct_echo(target_host, target_port, authority, path).await,
        Some(raw) if raw.eq_ignore_ascii_case("direct") => {
            direct_echo(target_host, target_port, authority, path).await
        }
        Some(raw) => {
            let proxy = ProxyUrl::parse(raw)?;
            if proxy.scheme == "http" {
                let auth_header = proxy_auth_header(proxy.auth.as_deref());
                return tokio::time::timeout(ECHO_TIMEOUT, async {
                    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                        .await
                        .ok()?;
                    let request = format!(
                        "GET {url} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\n{auth_header}Connection: close\r\n\r\n"
                    );
                    stream.write_all(request.as_bytes()).await.ok()?;
                    read_http_body(&mut stream).await
                })
                .await
                .ok()
                .flatten();
            }
            if matches!(proxy.scheme.as_str(), "socks5" | "socks5h" | "socks") {
                return tokio::time::timeout(ECHO_TIMEOUT, async {
                    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                        .await
                        .ok()?;
                    socks5_connect(&mut stream, proxy.auth.as_deref(), target_host, target_port)
                        .await
                        .ok()?;
                    let request = format!(
                        "GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n"
                    );
                    stream.write_all(request.as_bytes()).await.ok()?;
                    read_http_body(&mut stream).await
                })
                .await
                .ok()
                .flatten();
            }
            None
        }
    }
}

async fn direct_echo(
    target_host: &str,
    target_port: u16,
    authority: &str,
    path: &str,
) -> Option<String> {
    tokio::time::timeout(ECHO_TIMEOUT, async {
        let mut stream = TcpStream::connect((target_host, target_port)).await.ok()?;
        let request = format!(
            "GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.ok()?;
        read_http_body(&mut stream).await
    })
    .await
    .ok()
    .flatten()
}

async fn read_http_body(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > 16384 {
            return None;
        }
    }
    let response = String::from_utf8(bytes).ok()?;
    let (headers, body) = response.split_once("\r\n\r\n")?;
    if !headers.lines().next()?.contains(" 200 ")
        || headers.to_ascii_lowercase().contains("transfer-encoding:")
    {
        return None;
    }
    Some(body.to_owned())
}

async fn probe(proxy: &ProxyUrl) -> Result<(), CoreError> {
    let target = (proxy.host.as_str(), proxy.port);
    let redacted = proxy.redacted_url();
    let failed = |detail: String| {
        CoreError::Agent(format!(
            "the proxy {redacted} is not usable ({detail}); start it, or set HTTPS_PROXY (or the system \
             proxy) to a working one"
        ))
    };
    match tokio::time::timeout(PROXY_CONNECT_TIMEOUT, TcpStream::connect(target)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(failed(err.to_string())),
        Err(_) => Err(failed(format!(
            "no connection within {}s",
            PROXY_CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// Fails when the proxy cannot carry a TLS handshake to `host`.
///
/// `CONNECT` is answered before the proxy has its upstream: a `200` only means the request
/// was understood, not that anything is behind it. The first byte the far end sends is the
/// first proof the tunnel reaches it, so a `ClientHello` goes in and a byte has to come
/// back.
async fn reach_through(proxy: &ProxyUrl, host: &str) -> Result<(), CoreError> {
    let redacted = proxy.redacted_url();
    let failed = |detail: String| {
        CoreError::Agent(format!(
            "the proxy {redacted} is up but cannot reach {host} ({detail}); its route to that host \
             looks dead — give the proxy a direct rule for it, switch its node, or set \
             HTTPS_PROXY to a working proxy"
        ))
    };
    let mut stream = match tokio::time::timeout(
        PROXY_CONNECT_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => return Err(failed(err.to_string())),
        Err(_) => {
            return Err(failed(format!(
                "no connection within {}s",
                PROXY_CONNECT_TIMEOUT.as_secs()
            )));
        }
    };
    if matches!(proxy.scheme.as_str(), "socks5" | "socks5h" | "socks") {
        if let Err(err) =
            tokio::time::timeout(REACH_TIMEOUT, socks5_connect(&mut stream, proxy.auth.as_deref(), host, 443))
                .await
                .unwrap_or_else(|_| {
                    Err(format!(
                        "SOCKS5 handshake timed out after {}s",
                        REACH_TIMEOUT.as_secs()
                    ))
                })
        {
            return Err(failed(err));
        }
    } else {
        let auth_header = proxy_auth_header(proxy.auth.as_deref());
        let connect = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n{auth_header}\r\n");
        if let Err(err) = stream.write_all(connect.as_bytes()).await {
            return Err(failed(err.to_string()));
        }
        let answer =
            match tokio::time::timeout(PROXY_CONNECT_TIMEOUT, read_answer(&mut stream)).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(err)) => return Err(failed(err.to_string())),
                Err(_) => {
                    return Err(failed(format!(
                        "no answer to CONNECT within {}s",
                        PROXY_CONNECT_TIMEOUT.as_secs()
                    )));
                }
            };
        let status = answer.lines().next().unwrap_or_default();
        if !status.contains(" 200") {
            return Err(failed(format!("CONNECT was answered `{status}`")));
        }
    }
    if let Err(err) = stream.write_all(&client_hello(host)).await {
        return Err(failed(err.to_string()));
    }
    let mut byte = [0u8; 1];
    match tokio::time::timeout(REACH_TIMEOUT, stream.read(&mut byte)).await {
        Ok(Ok(0)) => Err(failed("the tunnel closed without a byte of TLS".to_owned())),
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(failed(err.to_string())),
        Err(_) => Err(failed(format!(
            "no TLS answer within {}s",
            REACH_TIMEOUT.as_secs()
        ))),
    }
}

/// The proxy's `CONNECT` answer, up to and including its blank line: a header left in the
/// socket would be read back as if the far end had sent it.
async fn read_answer(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while answer.len() < CONNECT_ANSWER_LIMIT {
        if stream.read(&mut byte).await? == 0 {
            break;
        }
        answer.push(byte[0]);
        if answer.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

/// A minimal TLS 1.2 `ClientHello` for `host`.
///
/// Nothing is verified and nothing is derived from it: the only question is whether the far
/// end answers at all, and any server answers a well-formed hello with a `ServerHello` or an
/// alert. Written out by hand to keep a TLS stack out of the dependency tree of a health
/// check — a server that got this far is reachable, which is all [`reach_through`] reports.
fn client_hello(host: &str) -> Vec<u8> {
    let name = host.as_bytes();
    let mut server_name = Vec::new();
    server_name.extend_from_slice(&((name.len() + 3) as u16).to_be_bytes());
    server_name.push(0); // host_name
    server_name.extend_from_slice(&(name.len() as u16).to_be_bytes());
    server_name.extend_from_slice(name);

    let mut extensions = Vec::new();
    extensions.extend_from_slice(&[0x00, 0x00]); // server_name
    extensions.extend_from_slice(&(server_name.len() as u16).to_be_bytes());
    extensions.extend_from_slice(&server_name);

    let suites: [u16; 6] = [0xc02b, 0xc02f, 0x009c, 0x009d, 0x002f, 0x0035];
    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2
    body.extend_from_slice(&[0x5a; 32]); // random: fixed, nothing is derived from it
    body.push(0); // no session id
    body.extend_from_slice(&((suites.len() * 2) as u16).to_be_bytes());
    for suite in suites {
        body.extend_from_slice(&suite.to_be_bytes());
    }
    body.extend_from_slice(&[0x01, 0x00]); // one compression method: none
    body.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
    body.extend_from_slice(&extensions);

    let mut handshake = vec![0x01];
    handshake.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]); // 3-byte length
    handshake.extend_from_slice(&body);

    let mut record = vec![0x16, 0x03, 0x01]; // handshake, TLS 1.0 record version
    record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

fn format_redacted_auth(creds: &str) -> String {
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

/// The Windows system proxy, cached for [`SYSTEM_PROXY_TTL`] with when it was read.
static SYSTEM_PROXY: std::sync::LazyLock<
    std::sync::Mutex<Option<(std::time::Instant, Option<String>)>>,
> = std::sync::LazyLock::new(Default::default);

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

fn parse_macos_scutil_proxy(scutil: &str) -> Option<String> {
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

fn parse_proxy_settings(reg: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_windows_proxy_settings() {
        let reg =
            "\n    ProxyEnable    REG_DWORD    0x1\n    ProxyServer    REG_SZ    127.0.0.1:7890\n";
        assert_eq!(
            parse_proxy_settings(reg).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        let split = "ProxyEnable REG_DWORD 0x1\nProxyServer REG_SZ http=p:80;https=s:443\n";
        assert_eq!(parse_proxy_settings(split).as_deref(), Some("http://s:443"));
        assert_eq!(
            parse_proxy_settings("ProxyEnable REG_DWORD 0x0\nProxyServer REG_SZ p:1\n"),
            None
        );
    }

    #[test]
    fn reads_the_macos_scutil_proxy_settings() {
        let https = "  HTTPSEnable : 1\n  HTTPSPort : 7890\n  HTTPSProxy : 127.0.0.1\n";
        assert_eq!(
            parse_macos_scutil_proxy(https).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        let socks = "  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSPort : 1080\n  SOCKSProxy : 127.0.0.1\n";
        assert_eq!(
            parse_macos_scutil_proxy(socks).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(parse_macos_scutil_proxy("  HTTPSEnable : 0\n"), None);
    }

    #[test]
    fn reads_proxy_urls() {
        let parse = |raw: &str| ProxyUrl::parse(raw).map(|p| (p.host, p.port));
        assert_eq!(
            parse("http://127.0.0.1:7890"),
            Some(("127.0.0.1".into(), 7890))
        );
        assert_eq!(parse("127.0.0.1:7890"), Some(("127.0.0.1".into(), 7890)));
        assert_eq!(parse("socks5://10.0.0.1"), Some(("10.0.0.1".into(), 1080)));
        assert_eq!(
            parse("https://proxy.corp:8443/"),
            Some(("proxy.corp".into(), 8443))
        );
        assert_eq!(
            parse("http://user:pass@127.0.0.1:1080"),
            Some(("127.0.0.1".into(), 1080))
        );
        assert_eq!(parse("http://[::1]:7890"), Some(("::1".into(), 7890)));
        assert_eq!(parse(""), None);
        assert_eq!(parse("http://"), None);
    }

    #[test]
    fn loopback_always_bypasses_the_proxy() {
        assert_eq!(no_proxy_value(None), "localhost,127.0.0.1,::1");
        assert_eq!(
            no_proxy_value(Some("*.corp.example")),
            "localhost,127.0.0.1,::1,*.corp.example"
        );
        // A missing loopback form is added even when the inherited list has others: loopback
        // must never reach the proxy, whatever the person's own NO_PROXY says.
        assert_eq!(
            no_proxy_value(Some("localhost,10.0.0.0/8")),
            "127.0.0.1,::1,localhost,10.0.0.0/8"
        );
        // Every loopback form already listed: left alone rather than repeated.
        assert_eq!(
            no_proxy_value(Some("localhost,127.0.0.1,::1,10.0.0.0/8")),
            "localhost,127.0.0.1,::1,10.0.0.0/8"
        );
    }

    #[test]
    fn an_agents_own_proxy_wins_over_the_hubs() {
        let env = vec![("HTTPS_PROXY".to_owned(), "http://10.0.0.9:8080".to_owned())];
        assert_eq!(
            effective_proxy(&env).map(|proxy| proxy.url),
            Some("http://10.0.0.9:8080".to_owned())
        );
    }

    #[tokio::test]
    async fn a_dead_proxy_is_reported_before_a_cli_starts() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bound");
        let port = listener.local_addr().expect("address").port();
        let proxy = ProxyUrl::parse(&format!("http://127.0.0.1:{port}")).expect("parsed");
        assert!(probe(&proxy).await.is_ok());
        drop(listener);
        let err = probe(&proxy).await.expect_err("nothing listens there now");
        assert!(err.to_string().contains(&proxy.url), "{err}");
    }

    /// The length the TLS record at the front of `hello` announces, once its five-byte
    /// header is there.
    fn hello_record_len(hello: &[u8]) -> usize {
        match hello {
            [_, _, _, hi, lo, ..] => u16::from_be_bytes([*hi, *lo]) as usize,
            _ => 0,
        }
    }

    /// A listener standing in for a proxy: `answer` goes back once the `CONNECT` line has
    /// been read, then `payload` once the client's hello arrives. Without a payload the
    /// connection is dropped where a proxy with a dead route would leave it.
    ///
    /// It serves one connection after another: [`check_proxy`] first opens a port probe and
    /// only then the `CONNECT` the payload answers, so a single-accept stand-in would drop
    /// the second one.
    async fn fake_proxy(answer: &'static str, payload: Option<&'static [u8]>) -> ProxyUrl {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bound");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut seen = Vec::new();
                    let mut byte = [0u8; 1];
                    while !seen.ends_with(b"\r\n\r\n") {
                        if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        seen.push(byte[0]);
                    }
                    socket.write_all(answer.as_bytes()).await.expect("answered");
                    let Some(payload) = payload else {
                        return;
                    };
                    // Drain the whole hello first: closing with bytes still unread resets the
                    // connection on Windows, and the payload would be lost with it.
                    let mut hello = Vec::new();
                    let mut buffer = [0u8; 256];
                    while hello.len() < 5 || hello.len() < 5 + hello_record_len(&hello) {
                        let read = socket.read(&mut buffer).await.unwrap_or(0);
                        if read == 0 {
                            return;
                        }
                        hello.extend_from_slice(&buffer[..read]);
                    }
                    socket.write_all(payload).await.expect("payload");
                    let _ = socket.shutdown().await;
                });
            }
        });
        ProxyUrl::parse(&format!("http://127.0.0.1:{port}")).expect("parsed")
    }

    #[test]
    fn a_proxy_only_child_keeps_only_loopback_in_no_proxy() {
        // Whatever the hub inherited (its own NO_PROXY entries, a proxy or none at all),
        // a proxy_only child may bypass the proxy for loopback and nothing else.
        let env = [(
            crossagents_core::EGRESS_ENV.to_owned(),
            "proxy_only".to_owned(),
        )];
        let pairs = system_proxy_env_for(&env);
        let no_proxy: Vec<&str> = pairs
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(no_proxy.len(), 2, "{pairs:?}");
        assert!(no_proxy.iter().all(|v| *v == LOCAL_BYPASS), "{pairs:?}");
        assert_eq!(
            loopback_no_proxy_env_both(),
            vec![
                ("no_proxy".to_owned(), LOCAL_BYPASS.to_owned()),
                ("NO_PROXY".to_owned(), LOCAL_BYPASS.to_owned()),
            ]
        );
    }

    #[test]
    fn a_child_without_a_proxy_policy_keeps_the_inherited_no_proxy_merge() {
        // Unchanged for allow_direct and for sessions that name no policy.
        let direct = [(
            crossagents_core::EGRESS_ENV.to_owned(),
            "allow_direct".to_owned(),
        )];
        assert_eq!(system_proxy_env_for(&direct), system_proxy_env());
        assert_eq!(system_proxy_env_for(&[]), system_proxy_env());
    }

    #[tokio::test]
    async fn a_proxy_that_carries_tls_to_the_api_is_accepted() {
        let proxy = fake_proxy("HTTP/1.1 200 Connection established\r\n\r\n", Some(&[0x16])).await;
        let result = reach_through(&proxy, "api.example.test").await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn a_proxy_that_answers_connect_but_carries_nothing_is_reported() {
        // The failure that started this: `200 Connection established`, then silence.
        let proxy = fake_proxy("HTTP/1.1 200 Connection established\r\n\r\n", None).await;
        let err = reach_through(&proxy, "api.example.test")
            .await
            .expect_err("nothing came back");
        let message = err.to_string();
        assert!(message.contains("api.example.test"), "{message}");
        assert!(message.contains(&proxy.url), "{message}");
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_connect_is_reported() {
        let proxy = fake_proxy("HTTP/1.1 403 Forbidden\r\n\r\n", None).await;
        let err = reach_through(&proxy, "api.example.test")
            .await
            .expect_err("refused");
        assert!(err.to_string().contains("403"), "{err}");
    }

    #[tokio::test]
    async fn a_proxy_only_account_refuses_the_direct_fallback() {
        let proxy = fake_proxy("HTTP/1.1 403 Forbidden\r\n\r\n", None).await;
        let env = [("HTTPS_PROXY".to_owned(), proxy.url.clone())];
        let host = "proxy-only.example.test";
        let err = check_proxy(&env, Some(host), EgressPolicy::ProxyOnly)
            .await
            .expect_err("proxy_only never falls back");
        let message = err.to_string();
        assert!(message.contains(host), "{message}");
        assert!(message.contains("allow_direct"), "{message}");
        assert!(message.contains("protect this account"), "{message}");
        // Nothing was remembered that would send a later launch straight out.
        assert!(!goes_direct(host), "DIRECT_HOSTS must stay untouched");
    }

    #[test]
    fn proxy_only_refuses_when_no_proxy_is_configured() {
        let err = require_proxy(None, EgressPolicy::ProxyOnly).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("no proxy is configured"), "{message}");
        assert!(message.contains("HTTPS_PROXY"), "{message}");
        assert!(message.contains("egress_by_account"), "{message}");
        assert!(require_proxy(None, EgressPolicy::AllowDirect).is_ok());
    }

    #[tokio::test]
    async fn echo_uses_the_selected_proxy_and_never_contacts_the_echo_directly() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(
                String::from_utf8_lossy(&buf[..n])
                    .starts_with("GET http://echo.invalid/ip HTTP/1.0")
            );
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n192.0.2.1")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://echo.invalid/ip", &proxy)
                .await
                .as_deref(),
            Some("192.0.2.1")
        );
        server.await.unwrap();
        assert_eq!(proxy_echo("https://echo.invalid/ip", &proxy).await, None);
    }

    #[tokio::test]
    async fn a_remembered_direct_host_is_skipped_only_when_allowed() {
        let host = "fast-path.example.test";
        DIRECT_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_owned(), std::time::Instant::now());
        let carried = "HTTP/1.1 200 Connection established\r\n\r\n";
        let allowed = fake_proxy(carried, Some(&[0x16])).await;
        let env = [("HTTPS_PROXY".to_owned(), allowed.url.clone())];
        let extra = check_proxy(&env, Some(host), EgressPolicy::AllowDirect)
            .await
            .expect("the fast path bypasses the proxy");
        assert!(
            extra.iter().any(|(_, value)| value.contains(host)),
            "{extra:?}"
        );
        // proxy_only does not take the fast path: the proxy carries the traffic, so the
        // session runs through it and no direct exemption is handed out.
        let only = fake_proxy(carried, Some(&[0x16])).await;
        let env = [("HTTPS_PROXY".to_owned(), only.url.clone())];
        let extra = check_proxy(&env, Some(host), EgressPolicy::ProxyOnly)
            .await
            .expect("the proxy carries it");
        assert!(extra.is_empty(), "{extra:?}");
    }

    #[test]
    fn a_host_reached_directly_is_added_to_no_proxy() {
        let env = [("NO_PROXY".to_owned(), "localhost,127.0.0.1".to_owned())];
        assert_eq!(
            bypass_env(&env, "www.codebuddy.ai"),
            [
                (
                    "NO_PROXY".to_owned(),
                    "localhost,127.0.0.1,codebuddy.ai".to_owned()
                ),
                (
                    "no_proxy".to_owned(),
                    "localhost,127.0.0.1,codebuddy.ai".to_owned()
                ),
            ]
        );
        let env = [("NO_PROXY".to_owned(), "localhost,codebuddy.ai".to_owned())];
        assert_eq!(
            bypass_env(&env, "www.codebuddy.ai")[0].1,
            "localhost,codebuddy.ai"
        );
    }

    /// Live: a proxy at 127.0.0.1:7890 whose route to the host is dead, and a host that
    /// answers directly. Run by hand with `--ignored` on a machine set up that way.
    #[tokio::test]
    #[ignore]
    async fn a_dead_proxy_route_falls_back_to_direct() {
        let env = [("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned())];
        let extra = check_proxy(&env, Some("www.codebuddy.ai"), EgressPolicy::AllowDirect)
            .await
            .expect("falls back to direct");
        assert!(
            extra
                .iter()
                .any(|(_, value)| value.contains("codebuddy.ai")),
            "{extra:?}"
        );
    }

    #[test]
    fn the_hello_names_the_host_and_is_well_formed() {
        let hello = client_hello("api.example.test");
        assert_eq!(&hello[..3], &[0x16, 0x03, 0x01]);
        let record = u16::from_be_bytes([hello[3], hello[4]]) as usize;
        assert_eq!(record, hello.len() - 5);
        assert_eq!(hello[5], 0x01); // ClientHello
        let handshake = u32::from_be_bytes([0, hello[6], hello[7], hello[8]]) as usize;
        assert_eq!(handshake, record - 4);
        assert!(
            hello
                .windows(16)
                .any(|window| window == b"api.example.test")
        );
    }

    #[cfg(windows)]
    #[test]
    fn hide_console_preloads_the_node_windows_hide_patch() {
        let Some(script) = node_windows_hide_script() else {
            return;
        };
        assert!(script.is_file());
        let mut cmd = Command::new("node");
        cmd.env("NODE_OPTIONS", "--max-old-space-size=4096");
        hide_console(&mut cmd);
        hide_console(&mut cmd);
        let opts = cmd
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == "NODE_OPTIONS")
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
            .expect("NODE_OPTIONS set");
        let flag = format!("--require={}", script.display());
        assert!(opts.starts_with("--max-old-space-size=4096 "), "{opts}");
        assert_eq!(opts.matches(&flag).count(), 1, "{opts}");
    }

    #[test]
    fn explicit_proxy_sets_both_cases_and_strict_loopback_no_proxy() {
        assert!(!is_explicit_proxy_url(None));
        assert!(!is_explicit_proxy_url(Some("")));
        assert!(!is_explicit_proxy_url(Some("direct")));
        assert!(is_explicit_proxy_url(Some("127.0.0.1:7890")));
        assert!(is_explicit_proxy_url(Some("socks5://127.0.0.1:1080")));

        let env = explicit_proxy_env(Some("127.0.0.1:7890"));
        for key in [
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
        ] {
            assert!(
                env.iter()
                    .any(|(k, v)| k == key && v == "http://127.0.0.1:7890"),
                "missing {key} in {env:?}"
            );
        }
        assert!(
            env.iter()
                .any(|(k, v)| k == "NO_PROXY" && v == "localhost,127.0.0.1,::1"),
            "{env:?}"
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "no_proxy" && v == "localhost,127.0.0.1,::1"),
            "{env:?}"
        );
    }

    #[test]
    fn direct_proxy_clears_all_six_keys_and_sets_both_no_proxy_wildcards() {
        let env = explicit_proxy_env(Some("direct"));
        for key in [
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
        ] {
            assert!(
                env.iter().any(|(k, v)| k == key && v.is_empty()),
                "missing clear marker for {key} in {env:?}"
            );
        }
        assert!(
            env.iter().any(|(k, v)| k == "NO_PROXY" && v == "*"),
            "{env:?}"
        );
        assert!(
            env.iter().any(|(k, v)| k == "no_proxy" && v == "*"),
            "{env:?}"
        );
    }

    #[test]
    fn authenticated_proxy_urls_normalize_and_redact() {
        assert_eq!(
            normalize_proxy_url("user-vendor:secret123@sfoproxy.example.test:18080").as_deref(),
            Some("http://user-vendor:secret123@sfoproxy.example.test:18080")
        );
        assert_eq!(
            normalize_proxy_url("socks5://alice:p@ss@127.0.0.1:1080").as_deref(),
            Some("socks5://alice:p@ss@127.0.0.1:1080")
        );
        assert_eq!(
            normalize_proxy_url("http://bad\r\nuser:pass@127.0.0.1:8080"),
            None
        );
        assert_eq!(
            redact_proxy_url("http://user-vendor:secret123@sfoproxy.example.test:18080"),
            "http://user-vendor:***@sfoproxy.example.test:18080"
        );
        assert_eq!(
            redact_proxy_url("user-vendor:secret123@sfoproxy.example.test:18080"),
            "http://user-vendor:***@sfoproxy.example.test:18080"
        );
        assert_eq!(redact_proxy_url("direct"), "direct");
        assert_eq!(
            proxy_auth_header(Some("alice:wonderland")),
            "Proxy-Authorization: Basic YWxpY2U6d29uZGVybGFuZA==\r\n"
        );
        assert_eq!(
            proxy_auth_header(Some("alice%40org:p%3Ass")),
            format!(
                "Proxy-Authorization: Basic {}\r\n",
                STANDARD.encode(b"alice@org:p:ss")
            )
        );
        assert!(is_socks_proxy_url("socks5://127.0.0.1:1080"));
        assert!(is_socks_proxy_url("socks5h://user:pass@example.com:31080"));
        assert!(!is_socks_proxy_url("http://127.0.0.1:7890"));
        assert!(!is_socks_proxy_url("direct"));
    }

    #[tokio::test]
    async fn authenticated_http_proxy_echo_and_redacted_errors() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("alice:secret-pw@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.contains("Proxy-Authorization: Basic YWxpY2U6c2VjcmV0LXB3\r\n"),
                "{req}"
            );
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n198.51.100.2")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://echo.invalid/ip", &proxy)
                .await
                .as_deref(),
            Some("198.51.100.2")
        );
        server.await.unwrap();

        let parsed = ProxyUrl::parse(&format!("http://alice:secret-pw@127.0.0.1:{}", addr.port()))
            .expect("parsed");
        let err = probe(&parsed).await.expect_err("port now closed");
        let msg = err.to_string();
        assert!(!msg.contains("secret-pw"), "password leaked: {msg}");
        assert!(msg.contains("alice:***@127.0.0.1:"), "{msg}");
    }

    #[tokio::test]
    async fn authenticated_socks5_candidate_echo_speaks_rfc1929() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("socks5://bob:s3cr3t@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greet = [0u8; 4];
            stream.read_exact(&mut greet).await.unwrap();
            assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
            stream.write_all(&[0x05, 0x02]).await.unwrap();
            let mut auth = [0u8; 2];
            stream.read_exact(&mut auth).await.unwrap();
            assert_eq!(auth[0], 0x01);
            let mut user = vec![0u8; usize::from(auth[1])];
            stream.read_exact(&mut user).await.unwrap();
            assert_eq!(user, b"bob");
            let mut plen = [0u8; 1];
            stream.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; usize::from(plen[0])];
            stream.read_exact(&mut pass).await.unwrap();
            assert_eq!(pass, b"s3cr3t");
            stream.write_all(&[0x01, 0x00]).await.unwrap();

            let mut head = [0u8; 5];
            stream.read_exact(&mut head).await.unwrap();
            let mut rest = vec![0u8; usize::from(head[4]) + 2];
            stream.read_exact(&mut rest).await.unwrap();
            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                .await
                .unwrap();

            let mut req = [0u8; 512];
            let n = stream.read(&mut req).await.unwrap();
            assert!(String::from_utf8_lossy(&req[..n]).starts_with("GET /ip "));
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n203.0.113.9")
                .await
                .unwrap();
        });
        assert_eq!(
            candidate_echo("http://echo.invalid/ip", Some(&proxy))
                .await
                .as_deref(),
            Some("203.0.113.9")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_echo_supports_authenticated_socks5_and_rejects_direct() {
        assert_eq!(proxy_echo("http://echo.invalid/ip", "direct").await, None);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("socks5://bob:s3cr3t@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greet = [0u8; 4];
            stream.read_exact(&mut greet).await.unwrap();
            stream.write_all(&[0x05, 0x02]).await.unwrap();
            let mut auth = [0u8; 2];
            stream.read_exact(&mut auth).await.unwrap();
            let mut creds = vec![0u8; usize::from(auth[1]) + 1];
            stream.read_exact(&mut creds).await.unwrap();
            let mut pass = vec![0u8; usize::from(*creds.last().unwrap())];
            stream.read_exact(&mut pass).await.unwrap();
            stream.write_all(&[0x01, 0x00]).await.unwrap();
            let mut req = [0u8; 4];
            stream.read_exact(&mut req).await.unwrap();
            // 198.51.100.77 should be encoded with ATYP=0x01 (IPv4 literal), not 0x03!
            assert_eq!(req, [0x05, 0x01, 0x00, 0x01]);
            let mut dst = [0u8; 6];
            stream.read_exact(&mut dst).await.unwrap();
            assert_eq!(&dst[..4], &[198, 51, 100, 77]);
            assert_eq!(u16::from_be_bytes([dst[4], dst[5]]), 80);
            stream
                .write_all(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x50")
                .await
                .unwrap();
            let mut http_req = [0u8; 512];
            let n = stream.read(&mut http_req).await.unwrap();
            assert!(String::from_utf8_lossy(&http_req[..n]).starts_with("GET /ip "));
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n203.0.113.42")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://198.51.100.77/ip", &proxy)
                .await
                .as_deref(),
            Some("203.0.113.42")
        );
        server.await.unwrap();
    }

    #[test]
    fn hardens_proxy_parsing_redaction_env_precedence_and_windows_socks() {
        // Passwords containing `/`, `?`, `#`, `@` parse cleanly and redact without leaking prefix.
        let tricky = "http://user:p/a?s#s@proxy.example.test:18080";
        assert_eq!(normalize_proxy_url(tricky).as_deref(), Some(tricky));
        assert_eq!(
            redact_proxy_url(tricky),
            "http://user:***@proxy.example.test:18080"
        );

        // Invalid or out-of-range ports are rejected instead of wrapped as IPv6.
        assert_eq!(normalize_proxy_url("http://proxy.local:99999"), None);
        assert_eq!(normalize_proxy_url("http://proxy.local:0"), None);
        assert_eq!(normalize_proxy_url("http://proxy.local:"), None);
        assert_eq!(normalize_proxy_url("http://2001:db8::1"), None);
        assert_eq!(
            normalize_proxy_url("socks5://[::1]:1080").as_deref(),
            Some("socks5://[::1]:1080")
        );

        // `no_proxy_value` fills missing loopback entries even when `localhost` is present.
        assert_eq!(
            no_proxy_value(Some("localhost,internal.corp")),
            "127.0.0.1,::1,localhost,internal.corp"
        );

        // Overrides beat any inherited casing, and partial empty keys do not wipe explicit keys.
        let env = vec![
            ("HTTP_PROXY".to_owned(), String::new()),
            (
                "https_proxy".to_owned(),
                "socks5://127.0.0.1:31080".to_owned(),
            ),
        ];
        assert_eq!(
            effective_proxy_url(&env).as_deref(),
            Some("socks5://127.0.0.1:31080")
        );

        // Windows `socks=` scheme fallback.
        let reg = "ProxyEnable REG_DWORD 0x1\nProxyServer REG_SZ socks=127.0.0.1:10808\n";
        assert_eq!(
            parse_proxy_settings(reg).as_deref(),
            Some("socks5://127.0.0.1:10808")
        );
    }

    #[test]
    fn path_with_program_dir_appends_a_program_dir_that_is_not_on_path_only() {
        let rustup = Path::new("/Users/demo/.cargo/bin/cargo");
        let joined = path_with_program_dir(Some(OsStr::new("/usr/bin:/bin")), rustup);
        assert_eq!(joined, OsStr::new("/usr/bin:/bin:/Users/demo/.cargo/bin"));

        // Already on PATH: unchanged.
        let on_path = Path::new("/usr/bin/cargo");
        let joined = path_with_program_dir(Some(OsStr::new("/usr/bin:/bin")), on_path);
        assert_eq!(joined, OsStr::new("/usr/bin:/bin"));

        // No PATH at all: just the program's directory.
        let joined = path_with_program_dir(None, rustup);
        assert_eq!(joined, OsStr::new("/Users/demo/.cargo/bin"));
    }

    #[test]
    fn merge_path_dirs_prepends_program_parent_and_dedups_extra() {
        let joined = merge_path_dirs(
            Some(Path::new("/Users/demo/.nvm/versions/node/v22.22.2/bin/codebuddy")),
            Some(OsStr::new("/usr/bin:/bin")),
            &[
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/Users/demo/.nvm/versions/node/v22.22.2/bin"),
            ],
        );
        let dirs: Vec<PathBuf> = std::env::split_paths(&joined).collect();
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/Users/demo/.nvm/versions/node/v22.22.2/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );

        // Bare command names (`parent()` == `""`) must not inject an empty PATH segment.
        let bare = merge_path_dirs(
            Some(Path::new("codebuddy")),
            Some(OsStr::new("/usr/bin")),
            &[PathBuf::from("/opt/homebrew/bin")],
        );
        let bare_dirs: Vec<PathBuf> = std::env::split_paths(&bare).collect();
        assert_eq!(
            bare_dirs,
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/homebrew/bin")
            ]
        );
    }
}
