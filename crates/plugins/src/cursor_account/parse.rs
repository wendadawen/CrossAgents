use chrono::{DateTime, Utc};
use crossagents_core::{AccountStatus, LimitGroup, ModelInfo, RateWindow};
use serde_json::Value;

/// A billing cycle longer than a year is not taken for a window length.
const MAX_CYCLE_SECONDS: u64 = 366 * 24 * 60 * 60;

/// Computes `used / limit * 100` when both values are present and `limit > 0`.
fn cents_percent(used: Option<&Value>, limit: Option<&Value>) -> Option<f64> {
    let u = percent(used)?;
    let l = percent(limit)?;
    (l > 0.0).then(|| (u / l) * 100.0)
}

/// The current billing period's usage: `planUsage` (individual Pro/Ultra) and/or
/// `spendLimitUsage` (Team pooled/individual/overall spend limits). Every field is optional
/// and a missing or renamed one only leaves its part empty.
pub(super) fn apply_period_usage(status: &mut AccountStatus, value: &Value) {
    let plan = value.get("planUsage").filter(|plan| plan.is_object());
    let spend = value.get("spendLimitUsage").filter(|spend| spend.is_object());

    let total = plan.and_then(|p| {
        percent(p.get("totalPercentUsed")).or_else(|| {
            cents_percent(
                p.get("includedSpend").or_else(|| p.get("totalSpend")),
                p.get("limit"),
            )
        })
    });
    let auto = plan.and_then(|p| percent(p.get("autoPercentUsed")));
    let api = plan.and_then(|p| percent(p.get("apiPercentUsed")));

    let overall = spend.and_then(|s| cents_percent(s.get("overallUsed"), s.get("overallLimit")));
    let individual =
        spend.and_then(|s| cents_percent(s.get("individualUsed"), s.get("individualLimit")));
    let pooled = spend.and_then(|s| cents_percent(s.get("pooledUsed"), s.get("pooledLimit")));

    let primary = total.or(overall).or(individual).or(pooled);
    if primary.is_none() && auto.is_none() && api.is_none() {
        if status.rate_limits.is_empty()
            && status.limits.is_empty()
            && let Some(msg) = value
                .get("displayMessage")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            status.note = Some(match status.note.take() {
                Some(existing) if !existing.is_empty() => format!("{existing}; {msg}"),
                _ => msg.to_owned(),
            });
        }
        return;
    }
    // Milliseconds since the epoch, as a number or a numeric string.
    let start = millis(value.get("billingCycleStart"));
    let end = millis(value.get("billingCycleEnd"));
    let window_seconds = start
        .zip(end)
        .and_then(|(start, end)| end.checked_sub(start))
        .filter(|ms| *ms > 0)
        .and_then(|ms| u64::try_from(ms / 1000).ok())
        .filter(|seconds| *seconds > 0 && *seconds <= MAX_CYCLE_SECONDS);
    let resets_at = end.and_then(DateTime::<Utc>::from_timestamp_millis);
    let window = |name: &str, used: f64| RateWindow {
        name: name.to_owned(),
        used_percent: used.clamp(0.0, 100.0),
        window_seconds,
        resets_at,
        remaining: None,
        total: None,
    };

    let mut groups = Vec::new();
    if let Some(total_pct) = primary {
        let window = window("primary", total_pct);
        status.rate_limits = vec![window.clone()];
        groups.push(LimitGroup {
            id: "all".into(),
            name: None,
            model: None,
            windows: vec![window],
            reached: total_pct >= 100.0,
        });
    }
    for (id, name, used) in [
        ("auto", "Auto", auto),
        ("api", "API", api),
        ("individual", "个人限额", individual),
        ("pooled", "团队共享池", pooled),
    ] {
        if let Some(used) = used {
            groups.push(LimitGroup {
                id: id.into(),
                name: Some(name.into()),
                model: None,
                windows: vec![window("primary", used)],
                reached: used >= 100.0,
            });
        }
    }
    if total.is_some()
        && let Some(used) = overall
    {
        groups.push(LimitGroup {
            id: "overall".into(),
            name: Some("团队总额度".into()),
            model: None,
            windows: vec![window("primary", used)],
            reached: used >= 100.0,
        });
    }
    // One full pool (say API) only limits the models drawn from it: the account is at its
    // limit when the total (or team-wide) pool is full, or when every pool is.
    status.limit_reached = primary.is_some_and(|used| used >= 100.0)
        || overall.is_some_and(|used| used >= 100.0)
        || (!groups.is_empty() && groups.iter().all(|group| group.reached));
    status.limits = groups;
}

/// A percentage as a number or a numeric string; anything else (absent, blank, not a
/// number) is skipped.
fn percent(value: Option<&Value>) -> Option<f64> {
    let used = match value? {
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        value => value.as_f64()?,
    };
    (used.is_finite() && used >= 0.0).then_some(used)
}

/// An int64 as a number or a numeric string, for the epoch milliseconds the endpoint sends.
pub(super) fn millis(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// The models in `agent models`' list:
///
/// ```text
/// Available models
///
/// auto - Auto
/// gpt-5 (default)
/// sonnet-4-thinking - Sonnet 4 Thinking (current)
/// ```
///
/// Colours are dropped first (the CLI colours ids when it thinks it has a terminal).
pub(super) fn models_of(text: &str) -> Vec<ModelInfo> {
    let text = plain(text);
    let mut models = Vec::new();
    let mut listed = false;
    for line in text.lines() {
        let line = line.trim();
        if !listed {
            listed = line.starts_with("Available models");
            continue;
        }
        // The list starts after a blank line and ends at one.
        if line.is_empty() {
            if models.is_empty() {
                continue;
            }
            break;
        }
        if line.starts_with("Tip:") || line.starts_with("No models available") {
            break;
        }
        // ` (current, default)` and the like say more about the login, not the model.
        let entry = match line.rsplit_once(" (") {
            Some((entry, flags)) if flags.ends_with(')') => entry,
            _ => line,
        };
        let (id, name) = match entry.split_once(" - ") {
            Some((id, name)) => (id.trim(), name.trim()),
            None => (entry.trim(), ""),
        };
        if id.is_empty() || id.split_whitespace().count() != 1 {
            continue;
        }
        models.push(ModelInfo {
            id: id.to_owned(),
            name: if name.is_empty() { id } else { name }.to_owned(),
            description: None,
            context_window: None,
            credit_multiplier: None,
            speeds: Vec::new(),
            efforts: None,
        });
    }
    models
}

/// `text` without ANSI escape sequences (the model list's colours).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}
