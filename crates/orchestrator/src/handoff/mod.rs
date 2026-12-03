//! Handoff cards: each time a task changes hands — its
//! first worker, `task_assign`, a quota reroute, an escalation — the hub records what went
//! with it on the task and in the event stream, before the new worker hears of it. What the
//! worker before left is read before it goes; a part that cannot be read stays empty and
//! never holds up the handoff.
//!
//! A task may also say where its work goes: `spec.next` is
//! the step after it — a task key the hub releases once the task is accepted, or a teammate
//! for whom the hub opens that step — and `spec.on_reject` is where work goes back when it is
//! sent back: a step, whose worker takes it again, or a teammate. Both are optional and a
//! task without them changes hands exactly as it did before.


mod flow;
mod preview;
#[cfg(test)]
mod tests;

pub(crate) use flow::HandoffSpec;

use std::collections::HashMap;

use crossagents_core::{Agent, AgentId, PlannedTask, Task};
use serde_json::{Value, json};

use crate::brief;

/// Where a send-back would go, worked out before it happens.
pub(super) enum Route {
    /// To this teammate, in a new segment of its own: the step's worker, or the named one.
    Elsewhere(Box<Agent>, Target),
    /// To the worker the task already has.
    Own(Target),
    /// No route is set, or the run has no such step and no such teammate.
    None,
}

/// What the one handing the task over leaves with it.
#[derive(Debug, Default)]
pub(crate) struct Left {
    from: Option<AgentId>,
    from_name: Option<String>,
    files: Vec<String>,
    summary: Option<String>,
    open_questions: Vec<String>,
    context_tokens: Option<u64>,
}

impl Left {
    /// The same facts, for a new session of the same worker rather than another teammate
    /// (`crate::rework`).
    pub(crate) fn into_rework_facts(self, decisions: Vec<String>) -> brief::ReworkFacts {
        brief::ReworkFacts {
            files: self.files,
            summary: self.summary,
            decisions,
            open_questions: self.open_questions,
        }
    }
}

/// A place a handoff goes, as `spec.next` / `spec.on_reject` write it: a step of the run's
/// plan (a task key) or a teammate (an immutable id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// A step of the run's plan, by task key.
    Step(String),
    /// A teammate of the run, by id.
    Teammate(AgentId),
}

impl Target {
    /// Reads `raw` against `tasks`: `#b` always names step b; a bare name is a step when the
    /// run has one with that key, and an agent id otherwise. MCP resolves teammate names
    /// before storing the route.
    pub(crate) fn of(raw: &str, tasks: &[Task]) -> Option<Self> {
        let raw = raw.trim();
        let (key, forced) = match raw.strip_prefix('#') {
            Some(key) => (key.trim(), true),
            None => (raw, false),
        };
        if key.is_empty() {
            return None;
        }
        if forced || tasks.iter().any(|t| t.key == key) {
            return Some(Self::Step(key.to_owned()));
        }
        key.parse().ok().map(Self::Teammate)
    }

    pub(crate) fn name(&self) -> String {
        match self {
            Self::Step(key) => key.clone(),
            Self::Teammate(id) => id.to_string(),
        }
    }
}

/// The step `spec.next` names, as written; `None` when it sets none.
pub(crate) fn next_of(task: &Task) -> Option<&str> {
    task.spec
        .next
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Where `spec.on_reject` sends a task back, as written; `None` when it sets none.
pub(crate) fn on_reject_of(task: &Task) -> Option<&str> {
    task.spec
        .on_reject
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// What `spec.next` came to once a task was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NextStep {
    /// The step that is next, by task key.
    pub(crate) step: String,
    /// Who works it, as a person reads it.
    pub(crate) to: String,
    /// `true` when the hub opened the step: it was not in the plan.
    pub(crate) opened: bool,
    /// What the hub did about it, one line.
    pub(crate) about: String,
}

impl NextStep {
    pub(crate) fn json(&self) -> Value {
        json!({
            "step": self.step,
            "to": self.to,
            "opened": self.opened,
            "about": self.about,
        })
    }
}

/// `base`, or `base-2`, `base-3`… when the run already has a task with that key. Cut to the
/// longest key a plan allows, as `plan::validate` has it.
pub(super) fn free_key(tasks: &[Task], base: &str) -> String {
    const KEY_MAX: usize = 24;
    let mut base = base.to_owned();
    base.truncate(KEY_MAX);
    if !tasks.iter().any(|t| t.key == base) {
        return base;
    }
    for n in 2..1000 {
        let suffix = format!("-{n}");
        let mut head = base.clone();
        head.truncate(KEY_MAX - suffix.len());
        let candidate = format!("{}{suffix}", head.trim_end_matches('-'));
        if !tasks.iter().any(|t| t.key == candidate) {
            return candidate;
        }
    }
    base
}

/// How many times the same work may go back to the same step or teammate before the hub
/// stops: a bounce that would go on for ever is left with the lead
pub(crate) const MAX_BOUNCES: u32 = 3;

/// Where a review's change request goes (`Orchestrator::review_return`).
pub(crate) enum ReviewReturn {
    /// Back to the task's own worker, in its own segment of the task.
    Own,
    /// To the teammate or step `spec.on_reject` names, as it always has.
    Elsewhere,
    /// That teammate or step has had the work back [`MAX_BOUNCES`] times: the lead decides.
    Stopped(String),
}

/// A task as a plan would have written it, for checking the routing of a whole run.
pub(crate) fn planned(task: &Task) -> PlannedTask {
    PlannedTask {
        key: task.key.clone(),
        title: task.title.clone(),
        spec: task.spec.clone(),
        depends_on: task.depends_on.clone(),
        assignee: None,
        reviewer: None,
        fresh: true,
        restore: false,
        reviewer_fresh: true,
    }
}

/// The names `spec.next` and `spec.on_reject` of `tasks` give, as written (`#b` as `b`),
/// without repeats.
pub(crate) fn route_names(tasks: &[PlannedTask]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for task in tasks {
        for raw in [task.spec.next.as_deref(), task.spec.on_reject.as_deref()]
            .into_iter()
            .flatten()
        {
            let raw = raw.trim();
            let name = raw.strip_prefix('#').map(str::trim).unwrap_or(raw);
            if !name.is_empty() && !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
    }
    names
}

/// What is wrong with the routing of `tasks`, given the
/// steps the plan or the run has and the sessions of the workspace that may take work back:
/// a name that is neither, one that is the task's own key, and a `next` step in an earlier
/// stage, which the stage gate would never release. Every problem is returned.
pub(crate) fn route_problems(tasks: &[PlannedTask], sessions: &[String]) -> Vec<String> {
    let stages: HashMap<&str, Option<u32>> = tasks
        .iter()
        .map(|t| (t.key.as_str(), t.spec.stage))
        .collect();
    let mut problems = Vec::new();
    for task in tasks {
        for (field, raw) in [
            ("next", task.spec.next.as_deref()),
            ("on_reject", task.spec.on_reject.as_deref()),
        ] {
            let Some(raw) = raw.map(str::trim).filter(|n| !n.is_empty()) else {
                continue;
            };
            let name = raw.strip_prefix('#').map(str::trim).unwrap_or(raw);
            if name == task.key {
                problems.push(format!(
                    "task {:?}: {field} names the task itself",
                    task.key
                ));
                continue;
            }
            match stages.get(name) {
                Some(step_stage) => {
                    if field == "next"
                        && let (Some(own), Some(step)) = (task.spec.stage, *step_stage)
                        && step < own
                    {
                        problems.push(format!(
                            "task {:?} (stage {own}): next {name:?} is in stage {step}, which starts only before stage {own}",
                            task.key
                        ));
                    }
                }
                None => {
                    if !sessions.iter().any(|s| s == name) {
                        problems.push(format!(
                            "task {:?}: {field} names no task and no session {name:?} (agent_list lists the sessions)",
                            task.key
                        ));
                    }
                }
            }
        }
    }
    problems
}
