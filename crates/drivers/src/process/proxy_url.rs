use std::time::Duration;

use crossagents_core::process::NoWindow;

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

/// The host of a base URL: no scheme, credentials, port or path.
pub(crate) fn url_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let rest = raw.split_once("://").map_or(raw, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    // `host:port`, and `[::1]:port` for the rare IPv6 gateway.
    let host = match authority.strip_prefix('[') {
        Some(r) => r.split_once(']').map_or(r, |(h, _)| h),
        None => authority.split(':').next().unwrap_or(authority),
    };
    (!host.is_empty()).then(|| host.to_owned())
}

pub(crate) fn parse_host_port(host_port: &str, default_port: Option<u16>) -> Option<(&str, u16)> {
    if host_port.is_empty()
        || host_port
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b < 0x20 || b == 0x7f)
    {
        return None;
    }
    let (host, port) = match host_port.strip_prefix('[') {
        // `[::1]:7890`
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0)?,
                None if after.is_empty() => default_port?,
                None => return None,
            };
            (host, port)
        }
        None => {
            if host_port.matches(':').count() > 1 {
                return None;
            }
            match host_port.rsplit_once(':') {
                Some((host, port)) => {
                    let parsed = port.parse::<u16>().ok().filter(|p| *p > 0)?;
                    (host, parsed)
                }
                None => (host_port, default_port?),
            }
        }
    };
    if host.is_empty() {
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
        let (has_scheme, scheme, rest) = match raw.split_once("://") {
            Some((scheme, rest)) => (true, scheme, rest),
            None => (false, "http", raw),
        };
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(
            scheme.as_str(),
            "http" | "https" | "socks" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) {
            return None;
        }
        // Bare strings without a scheme must include an explicit `:port` so stray words
        // like `"not-a-valid-proxy"` or `"directx"` fail closed instead of becoming `:80`.
        let default_port = has_scheme.then_some(match scheme.as_str() {
            "https" => 443,
            "socks" | "socks4" | "socks4a" | "socks5" | "socks5h" => 1080,
            _ => 80,
        });
        let (auth, host, port) = if let Some((creds, after_at)) = rest.rsplit_once('@') {
            let hp = after_at.split(['/', '?', '#']).next()?;
            if let Some((h, p)) = parse_host_port(hp, default_port) {
                let creds = (!creds.is_empty()).then(|| creds.to_owned());
                (creds, h.to_owned(), p)
            } else {
                // Only valid without auth if no `/` / `?` / `#` precedes `@` in authority.
                let authority = rest.split(['/', '?', '#']).next()?;
                if authority.contains('@') {
                    return None;
                }
                let (h, p) = parse_host_port(authority, default_port)?;
                (None, h.to_owned(), p)
            }
        } else {
            let authority = rest.split(['/', '?', '#']).next()?;
            let (h, p) = parse_host_port(authority, default_port)?;
            (None, h.to_owned(), p)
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
pub(super) fn system_proxy() -> Option<String> {
    let now = std::time::Instant::now();
    {
        let cached = crate::lock_unpoisoned(&SYSTEM_PROXY);
        if let Some((read_at, value)) = cached.as_ref()
            && now.duration_since(*read_at) < SYSTEM_PROXY_TTL
        {
            return value.clone();
        }
    }
    let value = windows_proxy().or_else(macos_proxy);
    *crate::lock_unpoisoned(&SYSTEM_PROXY) = Some((now, value.clone()));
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

pub(in crate::process) fn parse_macos_scutil_proxy(scutil: &str) -> Option<String> {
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

pub(in crate::process) fn parse_proxy_settings(reg: &str) -> Option<String> {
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
