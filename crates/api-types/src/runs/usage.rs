use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How `GET /v1/usage` groups agents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum UsageGroup {
    Model,
    Run,
    #[default]
    Agent,
    /// One row per task (its key; `run_id` says which run it is in).
    Task,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageRow {
    /// The model, run id, task key or agent name.
    pub key: String,
    pub agents: u32,
    pub sessions: u32,
    /// Sum of the cost agents reported; 0 when none reported any.
    pub cost_usd: f64,
    /// Whether any agent in the group reported a cost.
    pub cost_reported: bool,
    #[serde(default)]
    pub estimated_cost_usd: Option<f64>,
    #[serde(default)]
    #[ts(type = "number")]
    pub cache_write_input: u64,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub requests: Option<u64>,
    /// Largest context (tokens) any session in the group reached.
    #[ts(type = "number")]
    pub peak_context: u64,
    /// For `by task`: the run the task is in.
    #[serde(default)]
    #[ts(optional)]
    pub run_id: Option<String>,
    /// Raw tokens the agents reported (`tokens.total`), and their kinds: input that missed the
    /// prompt cache, input served from it, and output (cache writes are `cache_write_input`).
    #[serde(default)]
    #[ts(type = "number", optional)]
    pub tokens: Option<u64>,
    #[serde(default)]
    #[ts(type = "number", optional)]
    pub new_input: Option<u64>,
    #[serde(default)]
    #[ts(type = "number", optional)]
    pub cached_input: Option<u64>,
    #[serde(default)]
    #[ts(type = "number", optional)]
    pub output: Option<u64>,
    /// Times the task was sent back for rework.
    #[serde(default)]
    #[ts(type = "number | null", optional)]
    pub rework: Option<u32>,
    /// Minutes from the task's first start to its end, or to now while it runs.
    #[serde(default)]
    #[ts(type = "number | null", optional)]
    pub minutes: Option<f64>,
    /// Seconds its acceptance checks and commands took.
    #[serde(default)]
    #[ts(type = "number | null", optional)]
    pub check_seconds: Option<f64>,
    /// For `by run`: the run's tasks, with their own figures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<UsageRow>,
    /// Caps that do not apply, and why (an unpriced model, no request counts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageResponse {
    pub by: UsageGroup,
    pub rows: Vec<UsageRow>,
    pub total_cost_usd: f64,
}
