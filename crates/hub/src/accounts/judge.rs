use chrono::{DateTime, Utc};

/// Whether an account has quota left.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Health {
    /// Nothing known yet (first read still running): treated as usable.
    Unknown,
    Ok,
    /// About to run out: a window at [`LOW_PERCENT`] or more.
    Low(String),
    /// Out: a window at 100%, the vendor says the limit is reached, or no credits left.
    Exhausted(String),
}

impl Health {
    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            Self::Low(why) | Self::Exhausted(why) => Some(why),
            _ => None,
        }
    }
}

/// A window this full counts as about to run out.
const LOW_PERCENT: f64 = 90.0;

/// How much of a window must be left, when it resets within [`EXPIRING_WITHIN`], for its
/// quota to be worth spending on more work now.
///
/// Half: below that, the quota left is about one turn, not enough to change what the run
/// plans, so a notice would only add noise. The reference example is 60% left.
const SPARE_PERCENT: f64 = 50.0;

/// How soon before its reset a window's leftover quota counts as about to be lost.
///
/// Two hours: long enough for a planner to read a notice and dispatch a task, short enough
/// that the notice is actionable. The reference example uses "2 hours".
const EXPIRING_WITHIN: chrono::Duration = chrono::Duration::hours(2);

/// What routing weighs an account by: its health, how full its fullest window is, when its
/// quota is replaced, and whether an expiry is about to waste a lot of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fit {
    pub health: Health,
    /// Percent used of the fullest window still running.
    pub fullest: Option<f64>,
    /// The name of that window, for saying why.
    pub fullest_window: Option<String>,
    /// When the running window that resets first is replaced (its unused quota is lost).
    pub resets_at: Option<DateTime<Utc>>,
    /// The vendor or an agent refused it since its last good reading: it goes last, but is
    /// still a candidate.
    pub failed: bool,
    /// A window that resets soon with much of it unused.
    pub expiring: Option<Expiring>,
    /// Why the account paused itself on a risk signal, if it did. Such an account is
    /// excluded from routing, not ranked lower.
    pub at_risk: Option<String>,
}

impl Fit {
    pub(crate) fn unknown() -> Self {
        Self {
            health: Health::Unknown,
            fullest: None,
            fullest_window: None,
            resets_at: None,
            failed: false,
            expiring: None,
            at_risk: None,
        }
    }
}

/// The running window that resets soon with the most unused quota, if any: use it or lose
/// it.
pub(crate) fn expiring_of(windows: &[crossagents_core::RateWindow]) -> Option<Expiring> {
    let now = Utc::now();
    windows
        .iter()
        .filter_map(|w| {
            let at = w.resets_at?;
            (at > now && at - now <= EXPIRING_WITHIN && 100.0 - w.used_percent >= SPARE_PERCENT)
                .then_some((w, at))
        })
        // Most left first: that is the quota worth planning for.
        .min_by(|(a, _), (b, _)| a.used_percent.total_cmp(&b.used_percent))
        .map(|(w, resets_at)| Expiring {
            window: w.name.clone(),
            remaining_percent: 100.0 - w.used_percent,
            resets_at,
        })
}

/// A quota window that resets soon with much of it unused: use it or lose it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Expiring {
    pub window: String,
    /// Percent of the window still unused.
    pub remaining_percent: f64,
    pub resets_at: DateTime<Utc>,
}

pub(super) fn judge(
    windows: &[crossagents_core::RateWindow],
    reached: Option<&str>,
    credits: Option<&crossagents_core::Credits>,
) -> Health {
    if let Some(why) = reached
        && !windows_expired(windows)
    {
        return Health::Exhausted(format!("its limit is reached ({why})"));
    }
    if let Some(credits) = credits
        && !credits.unlimited
        && let Some(balance) = credits
            .balance
            .as_deref()
            .and_then(|b| b.trim().parse::<f64>().ok())
        && balance <= 0.0
    {
        return Health::Exhausted("no credits left".into());
    }
    let fullest = windows
        .iter()
        .filter(|w| w.resets_at.is_none_or(|at| at > Utc::now()))
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
    match fullest {
        Some(w) if w.used_percent >= 100.0 => {
            Health::Exhausted(format!("its {} window is used up", w.name))
        }
        Some(w) if w.used_percent >= LOW_PERCENT => Health::Low(format!(
            "its {} window is {:.0}% used",
            w.name, w.used_percent
        )),
        _ => Health::Ok,
    }
}

pub(super) fn windows_expired(windows: &[crossagents_core::RateWindow]) -> bool {
    !windows.is_empty()
        && windows
            .iter()
            .all(|w| w.resets_at.is_some_and(|at| at <= Utc::now()))
}

// Claude's usage parser derives reached directly from the 100% windows. Other
// providers may report an independent refusal, so do not infer that it expired
// while any of their windows is still active or has no reset time.
fn reached_for_windows<'a>(
    reached: Option<&'a str>,
    windows: &[crossagents_core::RateWindow],
    provider: &str,
) -> Option<&'a str> {
    if provider == "claude" {
        let mut exhausted = windows
            .iter()
            .filter(|w| w.used_percent >= 100.0)
            .peekable();
        if exhausted.peek().is_some()
            && exhausted.all(|w| w.resets_at.is_some_and(|at| at <= Utc::now()))
        {
            return None;
        }
    }
    reached
}

pub(super) fn matching_top_group(
    windows: &[crossagents_core::RateWindow],
    groups: &[crossagents_core::LimitGroup],
) -> Option<String> {
    if windows.is_empty() {
        return None;
    }
    let mut matches = groups.iter().filter(|g| g.windows == windows);
    let first = matches.next()?;
    matches.next().is_none().then(|| first.id.clone())
}

pub(super) fn group_applies(
    group: &crossagents_core::LimitGroup,
    model: Option<&str>,
    provider: &str,
) -> bool {
    if provider == "cursor" && group.model.is_none() {
        // Cursor's pools: "all" and the team-wide "overall" cover every model. Auto draws
        // from its own pool; which pool another model draws from is not known, so a full
        // API / individual / pooled pool does not stop it (a real refusal marks that model).
        return match group.id.as_str() {
            "all" | "overall" => true,
            "auto" => {
                model.is_none_or(|m| matches!(m.to_ascii_lowercase().as_str(), "default" | "auto" | ""))
            }
            _ => false,
        };
    }
    let scoped = group.model.as_deref().or_else(|| {
        (provider == "claude" && group.id != "all").then_some(group.id.as_str())
    });
    let Some(scope) = scoped else {
        return true;
    };
    let Some(model) = model else {
        return true;
    };
    let scope = scope.to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    if matches!(model.as_str(), "default" | "auto" | "") {
        return true;
    }
    if scope == model {
        return true;
    }
    if matches!(scope.as_str(), "opus" | "sonnet" | "haiku" | "fable") {
        return model
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part == scope);
    }
    if provider == "claude" && group.model.is_none() {
        let parts: Vec<_> = model.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        return parts.contains(&scope.as_str());
    }
    false
}

pub(super) struct ModelJudgeInput<'a> {
    pub windows: &'a [crossagents_core::RateWindow],
    pub groups: &'a [crossagents_core::LimitGroup],
    pub model: Option<&'a str>,
    pub reached: Option<&'a str>,
    pub credits: Option<&'a crossagents_core::Credits>,
    pub top_group: Option<&'a str>,
    pub refusal: Option<&'a str>,
    pub provider: &'a str,
}

#[cfg(test)]
pub(super) fn judge_for_model(
    windows: &[crossagents_core::RateWindow],
    groups: &[crossagents_core::LimitGroup],
    model: Option<&str>,
    reached: Option<&str>,
    credits: Option<&crossagents_core::Credits>,
) -> Health {
    let top = matching_top_group(windows, groups);
    judge_for_model_with_top(ModelJudgeInput {
        windows,
        groups,
        model,
        reached,
        credits,
        top_group: top.as_deref(),
        refusal: None,
        provider: "",
    })
}

pub(super) fn judge_for_model_with_top(input: ModelJudgeInput<'_>) -> Health {
    let ModelJudgeInput {
        windows,
        groups,
        model,
        reached,
        credits,
        top_group,
        refusal,
        provider,
    } = input;
    let top = top_group.and_then(|id| groups.iter().find(|g| g.id == id));
    let label = |group: &crossagents_core::LimitGroup| match &group.name {
        Some(name) if name != &group.id => format!("limit group {} ({name})", group.id),
        _ => format!("limit group {}", group.id),
    };
    let tagged = |health: Health, group: &crossagents_core::LimitGroup| match health {
        Health::Exhausted(why) => Health::Exhausted(format!("{}: {why}", label(group))),
        Health::Low(why) => Health::Low(format!("{}: {why}", label(group))),
        other => other,
    };
    if let Some(reason) = refusal {
        let health = Health::Exhausted(format!("its limit is reached ({reason})"));
        return match top {
            Some(group) => tagged(health, group),
            None => health,
        };
    }
    // Credits are account-wide, including when the last update belongs to another model.
    let mut result = judge(&[], None, credits);
    if matches!(result, Health::Exhausted(_)) {
        return result;
    }
    if top.is_none_or(|g| group_applies(g, model, provider)) {
        let health = judge(
            windows,
            reached_for_windows(reached, windows, provider),
            None,
        );
        result = match top {
            Some(group) => tagged(health, group),
            None => health,
        };
        if matches!(result, Health::Exhausted(_)) {
            return result;
        }
    }
    for group in groups.iter().filter(|g| group_applies(g, model, provider)) {
        let health = judge(
            &group.windows,
            reached_for_windows(
                group.reached.then_some("limit reached"),
                &group.windows,
                provider,
            ),
            None,
        );
        match health {
            Health::Exhausted(_) => return tagged(health, group),
            Health::Low(_) if !matches!(result, Health::Low(_)) => result = tagged(health, group),
            _ => {}
        }
    }
    result
}
