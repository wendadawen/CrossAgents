//! Who may call what: credentials have a
//! level, routes require one. The routes say nothing about credentials; A1 (users and
//! devices) replaces how a credential gets its level, not this table.

use axum::http::Method;

/// What a credential may do; each level includes the ones before it.
pub use crossagents_core::DeviceLevel as Level;

/// What a presented token turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Grant {
    Level(Level),
    /// An agent's session token: it only reaches `/v1/me*`.
    Agent,
    Device {
        id: String,
        name: String,
        level: Level,
    },
}

impl Grant {
    pub(crate) fn can_serve_browser(&self) -> bool {
        matches!(self, Self::Level(level) | Self::Device { level, .. } if *level >= Level::Write)
    }
}

#[cfg(test)]
impl Grant {
    pub(crate) fn is_person(&self) -> bool {
        matches!(self, Self::Level(_) | Self::Device { .. })
    }
}

/// The level `method` on the route `pattern` (as the router names it, e.g.
/// `/v1/accounts/{id}`) requires: reading is read; changing is write, except what touches
/// credentials or the hub's life, which is admin.
pub(crate) fn required(method: &Method, pattern: &str) -> Level {
    if let Some(level) = push_level(method, pattern) {
        return level;
    }
    let admin = matches!(
        (method.as_str(), pattern),
        ("POST", "/v1/devices")
            | ("DELETE", "/v1/devices/{id}")
            | ("POST", "/v1/devices/{id}/level")
            | ("POST", "/v1/hub/name")
            // Opens the hub to the outside, and a pairing code is a credential.
            | ("POST", "/v1/link")
            | ("POST", "/v1/link/invites")
            // Settings can restore automatic execution, enable hooks or change setting sources.
            | ("POST", "/v1/agents/{key}/settings")
            | ("PUT", "/v1/works/{id}/team-permission")
            | ("POST", "/v1/shutdown")
            | ("POST", "/v1/accounts")
            | ("DELETE", "/v1/accounts/{id}")
            | ("POST", "/v1/accounts/{id}/update")
            | ("POST", "/v1/accounts/{id}/self-check")
            | ("POST", "/v1/accounts/{id}/login")
            | ("POST", "/v1/accounts/{id}/egress")
            | ("POST", "/v1/egress/proxies")
            | ("POST", "/v1/network")
            | ("POST", "/v1/network/probe")
            // They run a program on this machine.
            | ("POST", "/v1/plugins/{name}/install")
            | ("POST", "/v1/plugins/{name}/upgrade")
            // It runs the CLIs' version commands, as those do.
            | ("POST", "/v1/plugins/refresh")
            // It starts the CLI for a real (if tiny) session, spending the account's quota.
            | ("POST", "/v1/plugins/{name}/self-check")
    ) || is_terminal(pattern);
    if admin {
        Level::Admin
    } else if *method == Method::GET || reads_only(pattern) {
        Level::Read
    } else {
        Level::Write
    }
}

/// Web Push routes (`crate::api::push`): reading the VAPID public key is read;
/// managing push subscriptions and sending a test notification require write; any unknown
/// `/v1/push/*` route fails closed to admin.
fn push_level(method: &Method, pattern: &str) -> Option<Level> {
    match (method.as_str(), pattern) {
        ("GET", "/v1/push/vapid-key") => Some(Level::Read),
        ("POST" | "DELETE", "/v1/push/subscriptions") | ("POST", "/v1/push/test") => {
            Some(Level::Write)
        }
        _ if pattern == "/v1/push" || pattern.starts_with("/v1/push/") => Some(Level::Admin),
        _ => None,
    }
}

/// A terminal runs what is typed into it as this machine's user, and reading one shows whatever
/// that printed, tokens included: every route, reading too, is admin.
fn is_terminal(pattern: &str) -> bool {
    pattern == "/v1/terminals" || pattern.starts_with("/v1/terminals/")
}

/// POSTs that only read without mutating hub state or only update the caller's own identity:
/// `files/resolve` answers which paths name something inside a workspace; `/v1/devices/self/name`
/// lets any authenticated client sync its own display name.
fn reads_only(pattern: &str) -> bool {
    pattern.ends_with("/files/resolve") || pattern == "/v1/devices/self/name"
}

/// `None` when `grant` may call the route, else why not (for a 403).
pub(crate) fn refusal(grant: &Grant, method: &Method, pattern: &str) -> Option<String> {
    let needed = required(method, pattern);
    if *method == Method::POST && pattern == "/v1/shutdown" && matches!(grant, Grant::Device { .. })
    {
        return Some("device credentials cannot shut down the hub; use the local CLI".into());
    }
    match grant {
        Grant::Agent => Some(format!(
            "an agent's session token reaches /v1/me only; {method} {pattern} needs the {} level",
            needed.word()
        )),
        Grant::Level(level) | Grant::Device { level, .. } if *level < needed => Some(format!(
            "this credential has the {} level; {method} {pattern} needs {}",
            level.word(),
            needed.word()
        )),
        Grant::Level(_) | Grant::Device { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_follow_levels() {
        use crossagents_core::DeviceLevel;
        assert!(Grant::Level(Level::Admin).is_person());
        assert!(Grant::Level(Level::Read).is_person());
        assert!(!Grant::Agent.is_person());
        let routes = [
            (Method::GET, "/v1/devices", Level::Read),
            (Method::POST, "/v1/devices", Level::Admin),
            (Method::DELETE, "/v1/devices/{id}", Level::Admin),
            (Method::POST, "/v1/devices/self/name", Level::Read),
            (Method::POST, "/v1/hub/name", Level::Admin),
            (Method::POST, "/v1/works", Level::Write),
            (Method::POST, "/v1/agents/{key}/settings", Level::Admin),
            (Method::GET, "/v1/terminals/{id}/output", Level::Admin),
        ];
        for (level, expected) in [
            (DeviceLevel::Read, Level::Read),
            (DeviceLevel::Write, Level::Write),
            (DeviceLevel::Admin, Level::Admin),
        ] {
            let device = Grant::Device {
                id: "id".into(),
                name: "laptop".into(),
                level,
            };
            assert!(device.is_person());
            for (method, path, needed) in &routes {
                assert_eq!(required(method, path), *needed);
                let denied = refusal(&device, method, path);
                assert_eq!(
                    denied.is_none(),
                    expected >= *needed,
                    "{level:?} {method} {path}"
                );
            }
            // Even an Admin paired client cannot stop the Hub process over HTTP.
            assert!(refusal(&device, &Method::POST, "/v1/shutdown").is_some());
        }
    }
    #[test]
    fn levels_follow_the_api_auth_table() {
        assert_eq!(required(&Method::GET, "/v1/agents"), Level::Read);
        assert_eq!(required(&Method::GET, "/v1/accounts/{id}"), Level::Read);
        assert_eq!(
            required(&Method::POST, "/v1/agents/{key}/messages"),
            Level::Write
        );
        assert_eq!(required(&Method::DELETE, "/v1/agents/{key}"), Level::Write);
        assert_eq!(required(&Method::POST, "/v1/shutdown"), Level::Admin);
        assert_eq!(
            required(&Method::POST, "/v1/agents/{key}/settings"),
            Level::Admin
        );
        assert_eq!(required(&Method::PUT, "/v1/works/{id}/team-permission"), Level::Admin);
        assert!(refusal(&Grant::Level(Level::Write), &Method::PUT, "/v1/works/{id}/team-permission").is_some());
        assert!(refusal(&Grant::Agent, &Method::PUT, "/v1/works/{id}/team-permission").is_some());
        assert_eq!(required(&Method::POST, "/v1/works"), Level::Write);
        assert_eq!(
            required(&Method::POST, "/v1/accounts/{id}/login"),
            Level::Admin
        );
        assert_eq!(required(&Method::DELETE, "/v1/accounts/{id}"), Level::Admin);
        assert_eq!(
            required(&Method::POST, "/v1/accounts/{id}/update"),
            Level::Admin
        );
        assert_eq!(
            required(&Method::POST, "/v1/accounts/{id}/self-check"),
            Level::Admin
        );
        assert_eq!(
            required(&Method::POST, "/v1/plugins/{name}/install"),
            Level::Admin
        );
        assert_eq!(
            required(&Method::POST, "/v1/plugins/{name}/upgrade"),
            Level::Admin
        );
        // Looking for the CLIs again runs their version commands.
        assert_eq!(required(&Method::POST, "/v1/plugins/refresh"), Level::Admin);
        assert_eq!(
            required(&Method::POST, "/v1/plugins/{name}/self-check"),
            Level::Admin
        );
        // Asking which paths are inside a workspace reads; nothing changes.
        assert_eq!(
            required(&Method::POST, "/v1/agents/{key}/files/resolve"),
            Level::Read
        );
        assert_eq!(
            required(&Method::POST, "/v1/runs/{key}/tasks/{task}/files/resolve"),
            Level::Read
        );
        assert_eq!(
            required(&Method::GET, "/v1/runs/{key}/files/content"),
            Level::Read
        );
    }

    #[test]
    fn every_terminal_route_is_admin_even_reading() {
        for (method, pattern) in [
            (Method::GET, "/v1/terminals"),
            (Method::POST, "/v1/terminals"),
            (Method::DELETE, "/v1/terminals/{id}"),
            (Method::GET, "/v1/terminals/{id}/output"),
            (Method::POST, "/v1/terminals/{id}/input"),
            (Method::POST, "/v1/terminals/{id}/resize"),
            (Method::POST, "/v1/terminals/{id}/takeover"),
        ] {
            assert_eq!(
                required(&method, pattern),
                Level::Admin,
                "{method} {pattern}"
            );
        }
    }

    #[test]
    fn refusals_name_the_missing_level() {
        let read = Grant::Level(Level::Read);
        assert_eq!(refusal(&read, &Method::GET, "/v1/runs"), None);
        let why = refusal(&read, &Method::POST, "/v1/works").unwrap();
        assert!(
            why.contains("read level") && why.contains("needs write"),
            "{why}"
        );
        assert!(
            refusal(&Grant::Level(Level::Write), &Method::POST, "/v1/shutdown")
                .unwrap()
                .contains("needs admin")
        );
        assert_eq!(
            refusal(&Grant::Level(Level::Admin), &Method::POST, "/v1/shutdown"),
            None
        );
        assert!(refusal(&Grant::Agent, &Method::GET, "/v1/agents").is_some());
    }

    /// the Git view only reads, so the read-only credential reaches it.
    #[test]
    fn the_git_view_is_read_only() {
        for pattern in [
            "/v1/git/branches",
            "/v1/git/status",
            "/v1/git/commits/{sha}",
            "/v1/git/commits/{sha}/diff",
            "/v1/git/graph",
        ] {
            assert_eq!(required(&Method::GET, pattern), Level::Read, "{pattern}");
            assert_eq!(
                refusal(&Grant::Level(Level::Read), &Method::GET, pattern),
                None,
                "{pattern}"
            );
        }
    }

    #[test]
    fn push_routes_require_expected_device_levels() {
        let routes = [
            (Method::GET, "/v1/push/vapid-key", Level::Read),
            (Method::POST, "/v1/push/subscriptions", Level::Write),
            (Method::DELETE, "/v1/push/subscriptions", Level::Write),
            (Method::POST, "/v1/push/test", Level::Write),
            (Method::POST, "/v1/push/unknown", Level::Admin),
        ];
        for (method, pattern, expected) in &routes {
            assert_eq!(required(method, pattern), *expected, "{method} {pattern}");
            assert!(
                refusal(&Grant::Agent, method, pattern).is_some(),
                "agent token must be refused on {method} {pattern}"
            );
        }
        for (level, expected) in [
            (Level::Read, Level::Read),
            (Level::Write, Level::Write),
            (Level::Admin, Level::Admin),
        ] {
            let device = Grant::Device {
                id: "dev-1".into(),
                name: "iphone".into(),
                level,
            };
            for (method, pattern, needed) in &routes {
                assert_eq!(
                    refusal(&device, method, pattern).is_none(),
                    expected >= *needed,
                    "{level:?} on {method} {pattern}"
                );
            }
        }
    }
}
