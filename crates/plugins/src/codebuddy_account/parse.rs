use std::collections::HashMap;
use std::path::Path;

use chrono::Utc;
use crossagents_core::{AccountStatus, DataSource, ModelInfo, RateWindow, mask_email};
use serde_json::Value;

/// The note when nothing says what is left; cleared once the billing summary does.
pub(super) const NO_QUOTA: &str = "CodeBuddy reports no plan or quota";

/// Plan and credits from a billing summary: one window per credit group that has any
/// (`CreditGroups`, e.g. "套餐基础积分" 466 of 500), else per package.
pub(super) fn read_summary(status: &mut AccountStatus, summary: &Value) {
    let number = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        Some(v) => v.as_f64(),
        None => None,
    };
    let windows_of = |key: &str, name_key: &str| -> Vec<RateWindow> {
        summary
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|group| {
                let total = number(group.get("CycleTotalCapacity"))?;
                if total <= 0.0 {
                    return None;
                }
                let remaining = number(group.get("CycleRemainCapacity"))
                    .unwrap_or(0.0)
                    .max(0.0);
                let used = number(group.get("CycleUsedCapacity")).unwrap_or(total - remaining);
                Some(RateWindow {
                    name: group.get(name_key)?.as_str()?.to_owned(),
                    used_percent: (used / total * 100.0).clamp(0.0, 100.0),
                    window_seconds: None,
                    resets_at: None,
                    remaining: Some(round2(remaining)),
                    total: Some(round2(total)),
                })
            })
            .collect()
    };
    let mut windows = windows_of("CreditGroups", "Name");
    if windows.is_empty() {
        windows = windows_of("Packages", "PackageCode");
    }
    let left = number(summary.get("TotalCredits"))
        .unwrap_or_else(|| windows.iter().filter_map(|w| w.remaining).sum());
    let summary_plan = summary
        .get("SubscriptionPackageName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if summary_plan.is_some() {
        status.plan = summary_plan;
    }
    status.limit_reached = !windows.is_empty() && left <= 0.0;
    status.rate_limits = windows;
    status.source = Some(DataSource::Live);
    status.as_of = Some(Utc::now());
    // Said only when the login is shared; otherwise the figures speak for themselves.
    if status.note.as_deref() == Some(NO_QUOTA) {
        status.note = None;
    }
}

pub(super) fn apply_enterprise_quota_note(
    status: &mut AccountStatus,
    enterprise_name: Option<&str>,
) {
    if let Some(ent) = enterprise_name
        && status.rate_limits.is_empty()
        && status.limits.is_empty()
        && status.credits.is_none()
        && status.note.is_none()
    {
        status.note = Some(format!("企业版（{ent}）统一配额，无个人积分包"));
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Each model's credit multiplier for the user `uid` (`"x0.69 credits"` → 0.69), from the
/// model list the CLI caches under `local_storage/` (one JSON file per cached request, named
/// by a hash, holding `[{ userId, data: { models } }]`). Undocumented: anything that does not
/// fit is skipped, and no multipliers is a fine answer.
pub(super) fn multipliers(home: &Path, uid: &str) -> HashMap<String, f64> {
    let mut rates = HashMap::new();
    let Ok(files) = std::fs::read_dir(home.join("local_storage")) else {
        return rates;
    };
    for file in files.flatten() {
        let Ok(text) = std::fs::read_to_string(file.path()) else {
            continue;
        };
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let models = entries
            .iter()
            .filter(|e| e.get("userId").and_then(Value::as_str) == Some(uid))
            .filter_map(|e| e.pointer("/data/models")?.as_array())
            .flatten();
        for model in models {
            let (Some(id), Some(credits)) = (
                model.get("id").and_then(Value::as_str),
                model.get("credits").and_then(Value::as_str),
            ) else {
                continue;
            };
            let rate = credits
                .trim()
                .trim_start_matches(['x', 'X', '×'])
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<f64>().ok());
            if let Some(rate) = rate {
                rates.insert(id.to_owned(), rate);
            }
        }
    }
    rates
}

/// Login state and identity from an `initialize` answer: `account` is null when signed out.
/// Only harmless fields are read here; the login's token in it is used only to ask for the
/// billing summary. Returns `enterpriseName` when present.
pub(super) fn read_initialize(
    status: &mut AccountStatus,
    init: &Value,
    shares_login: bool,
) -> Option<String> {
    let account = init.get("account").filter(|a| a.is_object());
    status.logged_in = account.is_some();
    let acct_type = account
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    status.auth_mode = acct_type.map(str::to_owned);

    let field = |key: &str| {
        account
            .and_then(|a| a.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let enterprise = field("enterpriseName");
    let email = field("email");
    let user = field("userName").or_else(|| field("nickname"));
    status.email = match (email, user, enterprise.as_deref()) {
        (Some(em), _, Some(ent)) => Some(format!("{} · {ent}", mask_email(&em))),
        (Some(em), _, None) => Some(mask_email(&em)),
        (None, Some(u), Some(ent)) => Some(format!("{u} · {ent}")),
        (None, Some(u), None) => Some(u),
        (None, None, Some(ent)) => Some(ent.to_owned()),
        (None, None, None) => None,
    };
    if let Some(ent) = enterprise.as_deref() {
        status.plan = Some(match acct_type {
            Some(t) => format!("企业版（{ent}）· {t}"),
            None => format!("企业版（{ent}）"),
        });
    } else if let Some(t) = acct_type
        && t != "personal"
    {
        status.plan = Some(t.to_owned());
    }

    status.source = Some(DataSource::Live);
    status.as_of = Some(Utc::now());
    status.note = Some(
        if !status.logged_in {
            "not logged in"
        } else if shares_login {
            "CodeBuddy keeps one login per user of this machine; this account uses it too"
        } else {
            NO_QUOTA
        }
        .into(),
    );
    enterprise
}

/// The models the CLI offers (`initialize`), its current one first.
pub(super) fn models_of(init: &Value) -> Vec<ModelInfo> {
    let current = init.get("currentModelId").and_then(Value::as_str);
    let mut models: Vec<ModelInfo> = init
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?.to_owned();
            Some(ModelInfo {
                name: m
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                description: m
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
                id,
            })
        })
        .collect();
    if let Some(at) = models.iter().position(|m| Some(m.id.as_str()) == current) {
        let first = models.remove(at);
        models.insert(0, first);
    }
    models
}
