use chrono::{DateTime, Utc};
use crossagents_core::driver::CommandInvocation;
use crossagents_core::{
    AgentCommand, AgentCommandKind, ContextPart, Credits, LimitGroup, PermissionDecision,
    PermissionRequest, RateLimits, RateWindow,
};
use serde_json::{Value, json};

use super::flavor::Flavor;
use super::tools::tool_call;

/// A `can_use_tool` request as the hub sees it.
pub(crate) fn permission_request(request_id: &str, request: &Value) -> PermissionRequest {
    let name = request
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("tool");
    let input = request.get("input").unwrap_or(&Value::Null);
    let (title, kind) = tool_call(name, input);
    let command = if matches!(name, "Bash" | "PowerShell") {
        input
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
    } else {
        None
    };
    PermissionRequest {
        id: request
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or(request_id)
            .to_owned(),
        turn_id: None,
        kind: match kind {
            "execute" => "command",
            "edit" => "file_change",
            other => other,
        }
        .to_owned(),
        title: command.map(str::to_owned).unwrap_or(title),
        command: command.map(|text| CommandInvocation::Shell(text.to_owned())),
    }
}

/// The answer to `can_use_tool`. CodeBuddy reads `allowed` and `reason` instead of
/// `behavior` and `message` (2.174): without them it takes every answer for a denial.
pub(crate) fn permission_response(decision: PermissionDecision, request: &Value, flavor: Flavor) -> Value {
    let mut answer = claude_permission_response(decision, request);
    if flavor == Flavor::Codebuddy {
        answer["allowed"] = json!(answer["behavior"] == "allow");
        if let Some(message) = answer.get("message").cloned() {
            answer["reason"] = message;
        }
    }
    answer
}

fn claude_permission_response(decision: PermissionDecision, request: &Value) -> Value {
    let input = request.get("input").cloned().unwrap_or(json!({}));
    match decision {
        PermissionDecision::Allow => json!({ "behavior": "allow", "updatedInput": input }),
        PermissionDecision::AllowForSession => {
            let mut answer = json!({ "behavior": "allow", "updatedInput": input });
            // Claude Code's own suggestion of a rule that stops this from asking again.
            if let Some(rules) = request
                .get("permission_suggestions")
                .filter(|s| s.is_array())
            {
                answer["updatedPermissions"] = rules.clone();
            }
            answer
        }
        // Said in full: told only "declined", models split the command and try the refused
        // part again on its own.
        PermissionDecision::Deny => json!({
            "behavior": "deny",
            "message": "Declined by CrossAgents: the person or the hub's rules refused this action. \
                        Do not retry it, in this or another form; carry on without it and say in \
                        your reply or report that it was refused.",
        }),
        PermissionDecision::Cancel => json!({
            "behavior": "deny",
            "message": "Declined by CrossAgents; the turn is stopped.",
            "interrupt": true,
        }),
    }
}

pub(super) const FIVE_HOURS: u64 = 5 * 3600;
const SEVEN_DAYS: u64 = 7 * 86_400;

fn window(name: &str, seconds: u64, percent: f64, resets_at: Option<DateTime<Utc>>) -> RateWindow {
    RateWindow {
        name: name.into(),
        used_percent: percent,
        window_seconds: Some(seconds),
        resets_at,
        remaining: None,
        total: None,
    }
}

fn seconds_window_length(name: &str) -> Option<u64> {
    match name {
        "five_hour" => Some(FIVE_HOURS),
        n if n.starts_with("seven_day") => Some(SEVEN_DAYS),
        _ => None,
    }
}

/// The per-turn quota report (`rate_limit_event`): utilization is 0..1, times are seconds.
pub(crate) fn rate_limit_event(info: &Value) -> RateLimits {
    let mut windows: Vec<RateWindow> = info
        .get("unifiedWindows")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, w)| {
            Some(window(
                name,
                seconds_window_length(name)?,
                w.get("utilization").and_then(Value::as_f64)? * 100.0,
                w.get("resetsAt")
                    .and_then(Value::as_i64)
                    .and_then(|s| DateTime::from_timestamp(s, 0)),
            ))
        })
        .collect();
    if windows.is_empty()
        && let (Some(name), Some(used)) = (
            info.get("rateLimitType").and_then(Value::as_str),
            info.get("utilization").and_then(Value::as_f64),
        )
        && let Some(seconds) = seconds_window_length(name)
    {
        windows.push(window(
            name,
            seconds,
            used * 100.0,
            info.get("resetsAt")
                .and_then(Value::as_i64)
                .and_then(|s| DateTime::from_timestamp(s, 0)),
        ));
    }
    windows.sort_by_key(|w| w.window_seconds);
    let rejected = info.get("status").and_then(Value::as_str) == Some("rejected");
    RateLimits {
        windows,
        reached: rejected.then(|| {
            info.get("rateLimitType")
                .and_then(Value::as_str)
                .unwrap_or("rate_limited")
                .to_owned()
        }),
        ..RateLimits::default()
    }
}

/// The slash commands and skills a `system`/`init` message declares (Claude Code's own:
/// `slash_commands` and `skills`, arrays of names). `None` for any other message, so callers
/// can tell "the CLI reported none" from "the CLI said nothing".
///
/// Claude Code also lists every skill's name in `slash_commands`, so a name can arrive twice:
/// it is kept once, as a skill, after the plain commands. Each name appears at most once.
pub(crate) fn commands(message: &Value) -> Option<Vec<AgentCommand>> {
    if message.get("type").and_then(Value::as_str) != Some("system")
        || message.get("subtype").and_then(Value::as_str) != Some("init")
    {
        return None;
    }
    let names = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            // The field carries names without `/`; a fork may keep it.
            .map(|name| name.trim_start_matches('/'))
            .filter(|name| !name.is_empty())
    };
    let skills: Vec<&str> = names("skills").collect();
    let mut seen = std::collections::HashSet::new();
    let mut commands = Vec::new();
    // A name that is also a skill is listed below as one, not here.
    for name in names("slash_commands") {
        if !skills.contains(&name) && seen.insert(name) {
            commands.push(AgentCommand {
                name: name.to_owned(),
                description: None,
                kind: AgentCommandKind::Command,
            });
        }
    }
    for name in skills {
        if seen.insert(name) {
            commands.push(AgentCommand {
                name: name.to_owned(),
                description: None,
                kind: AgentCommandKind::Skill,
            });
        }
    }
    Some(commands)
}

/// The categories of a `get_context_usage` answer; `None` without any.
pub(crate) fn context_parts(answer: &Value) -> Option<Vec<ContextPart>> {
    let categories = answer.get("categories")?.as_array()?;
    let parts: Vec<ContextPart> = categories
        .iter()
        .filter_map(|c| {
            Some(ContextPart {
                id: c.get("id")?.as_str()?.to_owned(),
                name: c.get("name")?.as_str()?.to_owned(),
                tokens: c.get("tokens")?.as_u64()?,
                kind: c
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("used")
                    .to_owned(),
            })
        })
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// A full read (`get_usage`): the plan, the five-hour and weekly windows, the per-model weekly
/// limits and extra usage. `None` when the account has no plan limits (an API key).
pub fn usage_limits(usage: &Value) -> Option<RateLimits> {
    let limits = usage.get("rate_limits").filter(|l| l.is_object())?;
    let window_at = |key: &str, name: &str, seconds: u64| {
        let w = limits.get(key).filter(|w| w.is_object())?;
        Some(window(
            name,
            seconds,
            w.get("utilization").and_then(Value::as_f64)?,
            w.get("resets_at")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok()),
        ))
    };
    let windows: Vec<RateWindow> = [
        window_at("five_hour", "five_hour", FIVE_HOURS),
        window_at("seven_day", "seven_day", SEVEN_DAYS),
    ]
    .into_iter()
    .flatten()
    .collect();
    let reached = windows.iter().any(|w| w.used_percent >= 100.0);
    let mut groups = vec![LimitGroup {
        id: "all".into(),
        name: None,
        model: None,
        windows: windows.clone(),
        reached,
    }];
    for (key, name) in [("seven_day_opus", "Opus"), ("seven_day_sonnet", "Sonnet")] {
        if let Some(w) = window_at(key, "seven_day", SEVEN_DAYS) {
            groups.push(LimitGroup {
                id: name.to_lowercase(),
                name: Some(name.into()),
                model: Some(name.to_lowercase()),
                reached: w.used_percent >= 100.0,
                windows: vec![w],
            });
        }
    }
    for scoped in limits
        .get("model_scoped")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = scoped.get("display_name").and_then(Value::as_str) else {
            continue;
        };
        let id = name.to_lowercase();
        if groups.iter().any(|g| g.id == id) {
            continue;
        }
        let used = scoped
            .get("utilization")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        groups.push(LimitGroup {
            id,
            name: Some(name.into()),
            model: None,
            reached: used >= 100.0,
            windows: vec![window(
                "seven_day",
                SEVEN_DAYS,
                used,
                scoped
                    .get("resets_at")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok()),
            )],
        });
    }
    let credits = limits
        .get("extra_usage")
        .filter(|e| e.get("is_enabled").and_then(Value::as_bool) == Some(true))
        .map(|extra| {
            let amount = |key: &str| extra.get(key).and_then(Value::as_f64);
            Credits {
                has_credits: true,
                unlimited: amount("monthly_limit").is_none(),
                balance: amount("monthly_limit")
                    .map(|limit| format!("{:.2}", limit - amount("used_credits").unwrap_or(0.0))),
            }
        });
    Some(RateLimits {
        windows,
        credits,
        plan: usage
            .get("subscription_type")
            .and_then(Value::as_str)
            .map(str::to_owned),
        reached: reached.then(|| "rate_limited".to_owned()),
        by_limit: groups,
        reset_credits: None,
    })
}
