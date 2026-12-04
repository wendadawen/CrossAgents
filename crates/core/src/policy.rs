//! How much a run may do without a person. Set once per run (or as
//! the hub's default); the hub enforces it, prompts do not.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PlanApproval {
    /// A person approves the plan before work starts.
    #[default]
    Required,
    /// Work starts as soon as the plan is in.
    Auto,
}

/// Whether a run's workers ask the person before dangerous actions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Pushes, publishing, CI changes and the like wait for the person's yes.
    #[default]
    Guard,
    /// Workers act without asking; the worktree is the only boundary.
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LandPolicy {
    /// A person lands the result on the base branch.
    #[default]
    Manual,
    /// The lead may merge the run into the base branch itself.
    Auto,
    /// The lead may only open a pull request.
    Pr,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AskPolicy {
    /// Agents may ask; questions wait for the answer.
    #[default]
    Allow,
    /// Agents may ask; after `ask_timeout_minutes` the default answer is used.
    Timeout,
    /// Agents decide for themselves.
    Deny,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunPolicy {
    /// None preserves H1: notifications only, no periodic recovery.
    #[serde(default)]
    pub continuation: Option<ContinuationPolicy>,
    #[serde(default)]
    pub plan_approval: PlanApproval,
    #[serde(default)]
    pub land: LandPolicy,
    #[serde(default)]
    pub human_ask: AskPolicy,
    /// For [`AskPolicy::Timeout`].
    #[serde(default = "default_ask_timeout")]
    pub ask_timeout_minutes: f64,
    /// Whether the lead may recruit teammates (H1-5), and how many at most.
    #[serde(default = "yes")]
    pub spawn: bool,
    #[serde(default = "default_max_agents")]
    pub max_agents: u32,
    /// Models a recruit may run (exact ids); absent: any model a logged-in account can run.
    #[serde(default)]
    pub spawn_models: Option<Vec<String>>,
    /// Whether workers ask before dangerous actions.
    #[serde(default)]
    pub approvals: ApprovalPolicy,
    /// Context tokens over which work sent back to its own worker (a failed check or review,
    /// `task_rework`, the person's send-back) goes to a new model session of that same agent,
    /// opened with a handover from the hub's records. Absent:
    /// [`DEFAULT_REWORK_NEW_SESSION_TOKENS`]; `0`: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional, type = "number"))]
    pub rework_new_session_tokens: Option<u64>,
}

/// The default of [`RunPolicy::rework_new_session_tokens`]. A starting point read off four
/// tasks, not a tuned value.
pub const DEFAULT_REWORK_NEW_SESSION_TOKENS: u64 = 150_000;

fn default_ask_timeout() -> f64 {
    30.0
}
fn yes() -> bool {
    true
}
fn default_max_agents() -> u32 {
    8
}

impl Default for RunPolicy {
    fn default() -> Self {
        Self {
            continuation: None,
            plan_approval: PlanApproval::default(),
            land: LandPolicy::default(),
            human_ask: AskPolicy::default(),
            ask_timeout_minutes: default_ask_timeout(),
            spawn: yes(),
            max_agents: default_max_agents(),
            spawn_models: None,
            approvals: ApprovalPolicy::default(),
            rework_new_session_tokens: None,
        }
    }
}

impl RunPolicy {
    /// The context size over which rework opens a new session; `None` when it never does.
    pub fn rework_new_session_at(&self) -> Option<u64> {
        match self
            .rework_new_session_tokens
            .unwrap_or(DEFAULT_REWORK_NEW_SESSION_TOKENS)
        {
            0 => None,
            n => Some(n),
        }
    }

    /// No person needed: plans start at once, the lead lands, questions fall back to
    /// their defaults after 30 minutes.
    pub fn hands_off() -> Self {
        Self {
            plan_approval: PlanApproval::Auto,
            land: LandPolicy::Auto,
            human_ask: AskPolicy::Timeout,
            ..Self::default()
        }
    }
}

/// Optional, bounded supervisor wakeups. The cap is per run, not per task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(default)]
pub struct ContinuationPolicy {
    pub max_attempts: u32,
    pub interval_seconds: u32,
}

impl Default for ContinuationPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            interval_seconds: 60,
        }
    }
}

/// An explicit update to a running round's policy. Omitted fields keep their current value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunPolicyUpdate {
    pub continuation: Option<ContinuationPolicyUpdate>,
    pub reset_attempts: bool,
    pub plan_approval: Option<PlanApproval>,
    pub land: Option<LandPolicy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuationPolicyUpdate {
    Disabled,
    Enabled {
        max_attempts: Option<u32>,
        interval_seconds: Option<u32>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let policy: RunPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(policy, RunPolicy::default());
        assert_eq!(policy.ask_timeout_minutes, 30.0);
        let auto: RunPolicy =
            serde_json::from_str(r#"{"plan_approval":"auto","land":"pr"}"#).unwrap();
        assert_eq!(auto.plan_approval, PlanApproval::Auto);
        assert_eq!(auto.land, LandPolicy::Pr);
        assert!(auto.continuation.is_none());
        let enabled: RunPolicy = serde_json::from_str(r#"{"continuation":{}}"#).unwrap();
        assert_eq!(enabled.continuation, Some(ContinuationPolicy::default()));
        assert_eq!(
            serde_json::from_value::<RunPolicy>(serde_json::to_value(&enabled).unwrap()).unwrap(),
            enabled
        );
    }
}
