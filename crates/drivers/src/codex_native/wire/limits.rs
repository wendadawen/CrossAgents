use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use crossagents_core::driver::CommandInvocation;
use crossagents_core::{
    Credits, LimitGroup, PermissionDecision, PermissionRequest, RateLimits, RateWindow, ResetCredit,
};
use serde_json::{Map, Value, json};

use super::method;

fn windows_of(snapshot: &Value) -> Vec<RateWindow> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| {
            let w = snapshot.get(name).filter(|w| w.is_object())?;
            Some(RateWindow {
                name: name.into(),
                used_percent: w.get("usedPercent").and_then(Value::as_f64).unwrap_or(0.0),
                window_seconds: w
                    .get("windowDurationMins")
                    .and_then(Value::as_u64)
                    .map(|m| m * 60),
                resets_at: w
                    .get("resetsAt")
                    .and_then(Value::as_i64)
                    .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
                remaining: None,
                total: None,
            })
        })
        .collect()
}

/// One limit of a snapshot: its id, name, model and windows.
fn limit_group(snapshot: &Value) -> LimitGroup {
    let text = |key: &str| snapshot.get(key).and_then(Value::as_str).map(str::to_owned);
    LimitGroup {
        id: text("limitId").unwrap_or_else(|| "default".into()),
        name: text("limitName"),
        model: text("normalModelSlug"),
        windows: windows_of(snapshot),
        reached: text("rateLimitReachedType").is_some()
            || snapshot.get("spendControlReached").and_then(Value::as_bool) == Some(true),
    }
}

/// The per-call quota update (`account/rateLimits/updated`): the limit in use.
pub(super) fn rate_limits(snapshot: &Value) -> RateLimits {
    let windows = windows_of(snapshot);
    let credits = snapshot
        .get("credits")
        .filter(|c| c.is_object())
        .map(|c| Credits {
            has_credits: c
                .get("hasCredits")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            unlimited: c.get("unlimited").and_then(Value::as_bool).unwrap_or(false),
            balance: c.get("balance").and_then(Value::as_str).map(str::to_owned),
        });
    let text = |key: &str| snapshot.get(key).and_then(Value::as_str).map(str::to_owned);
    RateLimits {
        windows,
        credits,
        plan: text("planType"),
        reached: text("rateLimitReachedType"),
        by_limit: vec![limit_group(snapshot)],
        reset_credits: None,
    }
}

/// A full read (`account/rateLimits/read`): every limit, and the reset credits.
pub(crate) fn rate_limits_read(result: &Value) -> Option<RateLimits> {
    let main = result.get("rateLimits").filter(|v| v.is_object())?;
    let mut limits = rate_limits(main);
    if let Some(by_id) = result.get("rateLimitsByLimitId").and_then(Value::as_object) {
        limits.by_limit = by_id.values().map(limit_group).collect();
        // The main limit first, the rest by id.
        let main_id = main
            .get("limitId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        limits
            .by_limit
            .sort_by_key(|g| (g.id != main_id, g.id.clone()));
    }
    let credits = result
        .pointer("/rateLimitResetCredits/credits")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|c| {
                    Some(ResetCredit {
                        id: c.get("id")?.as_str()?.to_owned(),
                        title: c
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("reset")
                            .to_owned(),
                        description: c
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        status: c
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("available")
                            .to_owned(),
                        expires_at: c
                            .get("expiresAt")
                            .and_then(Value::as_i64)
                            .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
                    })
                })
                .collect()
        });
    limits.reset_credits = Some(credits.unwrap_or_default());
    Some(limits)
}

/// The request as the hub sees it, or `None` for requests that are not permission asks.
pub(crate) fn permission_request(method: &str, params: &Value) -> Option<PermissionRequest> {
    let str_of = |key: &str| params.get(key).and_then(Value::as_str);
    let mut command = None;
    let (kind, title) = match method {
        method::COMMAND_APPROVAL | method::LEGACY_EXEC_APPROVAL => {
            // Only execCommandApproval defines an argv. The current protocol defines
            // a command string and its optional parsed actions are for display.
            command = match (method, params.get("command")) {
                (method::LEGACY_EXEC_APPROVAL, Some(Value::Array(parts))) => parts
                    .iter()
                    .map(|part| part.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .filter(|argv| argv.first().is_some_and(|arg| !arg.trim().is_empty()))
                    .map(CommandInvocation::Argv),
                (method::COMMAND_APPROVAL, Some(Value::String(text)))
                    if !text.trim().is_empty()
                        && params
                            .get("kind")
                            .is_none_or(|kind| kind.as_str() == Some("command")) =>
                {
                    Some(CommandInvocation::Shell(text.clone()))
                }
                _ => None,
            };
            let title = match &command {
                Some(CommandInvocation::Argv(argv)) => argv.join(" "),
                Some(CommandInvocation::Shell(text)) => text.clone(),
                None => str_of("reason")
                    .or_else(|| str_of("command").filter(|text| !text.trim().is_empty()))
                    .unwrap_or("run a command")
                    .to_owned(),
            };
            ("command", title)
        }
        method::FILE_CHANGE_APPROVAL | method::LEGACY_PATCH_APPROVAL => (
            "file_change",
            str_of("reason").unwrap_or("apply file changes").to_owned(),
        ),
        method::PERMISSIONS_APPROVAL => (
            "permissions",
            str_of("reason")
                .unwrap_or("grant additional permissions")
                .to_owned(),
        ),
        method::MCP_ELICITATION => (
            "mcp_elicitation",
            str_of("message").unwrap_or("MCP server input").to_owned(),
        ),
        _ => return None,
    };
    Some(PermissionRequest {
        id: ["approvalId", "itemId", "callId", "elicitationId"]
            .into_iter()
            .find_map(str_of)
            .unwrap_or_default()
            .to_owned(),
        turn_id: str_of("turnId").map(str::to_owned),
        kind: kind.to_owned(),
        title,
        command,
    })
}

/// The reply to a permission request, and the decision actually given (an MCP form cannot
/// be filled in on the hub's behalf, so elicitations are always declined).
pub(crate) fn permission_response(
    method: &str,
    params: &Value,
    decision: PermissionDecision,
) -> (Value, PermissionDecision) {
    use PermissionDecision::*;
    match method {
        method::LEGACY_EXEC_APPROVAL | method::LEGACY_PATCH_APPROVAL => {
            let answer = match decision {
                Allow => json!("approved"),
                AllowForSession => json!("approved_for_session"),
                Deny => json!({ "denied": { "rejection": "declined by CrossAgents" } }),
                Cancel => json!("abort"),
            };
            (json!({ "decision": answer }), decision)
        }
        method::PERMISSIONS_APPROVAL => {
            let (permissions, scope) = match decision {
                Allow | AllowForSession => {
                    let requested = params.get("permissions").cloned().unwrap_or(json!({}));
                    let granted: Map<String, Value> = requested
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, v)| !v.is_null())
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let scope = if decision == AllowForSession {
                        "session"
                    } else {
                        "turn"
                    };
                    (Value::Object(granted), scope)
                }
                Deny | Cancel => (json!({}), "turn"),
            };
            (
                json!({ "permissions": permissions, "scope": scope }),
                decision,
            )
        }
        method::MCP_ELICITATION => (
            json!({ "action": "decline", "content": null, "_meta": null }),
            Deny,
        ),
        _ => {
            let answer = match decision {
                Allow => "accept",
                AllowForSession => "acceptForSession",
                Deny => "decline",
                Cancel => "cancel",
            };
            (json!({ "decision": answer }), decision)
        }
    }
}

/// Sandbox and approval policy from the session's `config` (`sandbox`, `approval`) or, by
/// default, from its permission policy: bypass runs unrestricted (isolation comes from
/// the worktree), deny keeps Codex's workspace sandbox and asks.
pub(crate) fn policies(
    config: &Value,
    permission: crossagents_core::PermissionPolicy,
) -> (String, String) {
    let pick = |key: &str| config.get(key).and_then(Value::as_str).map(str::to_owned);
    let (sandbox, approval) = match permission {
        crossagents_core::PermissionPolicy::Bypass => ("danger-full-access", "never"),
        crossagents_core::PermissionPolicy::Deny => ("workspace-write", "on-request"),
        // Every command not known to be safe is asked about; the hub decides.
        crossagents_core::PermissionPolicy::Guard => ("danger-full-access", "untrusted"),
    };
    (
        pick("sandbox").unwrap_or_else(|| sandbox.into()),
        pick("approval").unwrap_or_else(|| approval.into()),
    )
}

/// Environment variables as a sorted list (process identity).
pub(crate) fn sorted_env(env: &[(String, String)]) -> Vec<(String, String)> {
    let map: BTreeMap<_, _> = env.iter().cloned().collect();
    map.into_iter().collect()
}
