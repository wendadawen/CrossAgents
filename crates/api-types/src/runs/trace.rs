use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crossagents_core::exec::{ExecutionId, ExecutionOutcome};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, McpExecutionKey, McpRequestKey, SuccessEvidence, ToolCallKey, ToolLifecycle,
    ToolOutcome,
};
use crossagents_core::{AgentId, CheckResult, Handoff, MessageId, StopReason};

/// `GET /v1/runs/{key}/trace`: what happened in a run, by task,
/// folded from the events (so it outlives the workers).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunTrace {
    pub run_id: Option<crossagents_core::RunId>,
    /// The lead's own turns and commands.
    pub lead: LaneTrace,
    pub tasks: Vec<TaskTrace>,
    pub spent: Spent,
    /// When the run's branch reached its base (`run.landed`), for the swimlane's 落地 node.
    #[serde(default)]
    #[ts(optional)]
    pub landed: Option<crossagents_core::Landing>,
}

/// Tokens and dollars the agents reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Spent {
    #[ts(type = "number")]
    pub tokens: u64,
    pub cost_usd: f64,
}

/// One dispatch of a task's worker: the accounts weighed for it, best first, and the one it
/// got.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DispatchTrace {
    pub at: DateTime<Utc>,
    /// The account the worker runs on; `None` when routing knew no account.
    pub account: Option<String>,
    /// The same vendor's accounts, best first, each with why it ranks there.
    pub candidates: Vec<crossagents_core::AccountCandidate>,
}

/// One task's story.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskTrace {
    pub task_id: Option<crossagents_core::TaskId>,
    pub key: String,
    pub title: Option<String>,
    pub status: Option<crossagents_core::TaskStatus>,
    /// Why the task failed, as recorded on it.
    pub failure: Option<String>,
    pub lane: LaneTrace,
    pub checks: Vec<CheckTrace>,
    /// Each time quota moved it (`task.rerouted`).
    pub rerouted: Vec<String>,
    /// Each dispatch of a worker for it (`task.routed`), with the accounts weighed and why.
    #[serde(default)]
    #[ts(as = "Option<Vec<DispatchTrace>>", optional)]
    pub dispatches: Vec<DispatchTrace>,
    /// Each time it changed hands (`task.handed_off`), oldest first.
    #[serde(default)]
    pub handoffs: Vec<Handoff>,
    /// The earliest thing that went wrong: a failed check, a failed command, a failed turn.
    pub first_failure: Option<String>,
    /// Each status change, oldest first (the swimlane's 提交, 重试, 合并 nodes).
    #[serde(default)]
    #[ts(as = "Option<Vec<StatusTrace>>", optional)]
    pub statuses: Vec<StatusTrace>,
}

/// A task moved from one status to another (`task.status_changed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StatusTrace {
    pub at: DateTime<Utc>,
    pub from: crossagents_core::TaskStatus,
    pub to: crossagents_core::TaskStatus,
    /// The worker it was with.
    pub agent: Option<AgentId>,
}

/// Something that happened to a lane's session rather than its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LaneMarkKind {
    /// The model or effort was switched (`agent.model_changed`).
    ModelChanged,
    /// The context shrank by much between two usage reports: it was compacted.
    Compacted,
    /// The agent asked the person (`human.asked`, a question).
    Asked,
    /// The person answered, or the default was taken.
    Answered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LaneMark {
    pub at: DateTime<Utc>,
    pub agent: AgentId,
    pub kind: LaneMarkKind,
    /// In words: `sonnet → opus`, `180k → 40k`, the question, the answer.
    pub text: Option<String>,
}

/// The agents that worked on something, and what they did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LaneTrace {
    pub agents: Vec<AgentId>,
    pub turns: Vec<TurnTrace>,
    pub commands: Vec<CommandTrace>,
    /// Actual Hub MCP requests, independent of vendor tool observations.
    pub mcp_requests: Vec<McpRequestTrace>,
    pub spent: Spent,
    /// Model switches, compactions, questions to the person and their answers, oldest first.
    #[serde(default)]
    #[ts(as = "Option<Vec<LaneMark>>", optional)]
    pub marks: Vec<LaneMark>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpRequestTrace {
    /// Historical boolean-only records have no authoritative request identity.
    pub key: Option<McpRequestKey>,
    pub agent: AgentId,
    pub tool: Option<String>,
    pub at: DateTime<Utc>,
    pub lifecycle: ToolLifecycle,
    pub caller_disconnected: bool,
    pub execution: Option<McpExecutionTrace>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpExecutionTrace {
    pub key: McpExecutionKey,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub lifecycle: ToolLifecycle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnTrace {
    pub agent: AgentId,
    pub message_id: MessageId,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub stop_reason: Option<StopReason>,
    /// An error or a process exit during the turn.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CommandTrace {
    /// Who ran it: the agent itself, or a checker through `workspace_run`.
    pub agent: AgentId,
    pub command: String,
    pub evidence: CommandTraceEvidence,
    #[ts(type = "number | null")]
    pub duration_ms: Option<u64>,
    pub at: DateTime<Utc>,
    /// The end of the reported output, when available.
    pub output_tail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(export)]
pub enum CommandTraceEvidence {
    LocalExecutor {
        execution_id: ExecutionId,
        outcome: ExecutionOutcome,
    },
    VendorTool {
        key: ToolCallKey,
        lifecycle: ToolLifecycle,
    },
    Unknown {
        checker: bool,
    },
}

impl CommandTraceEvidence {
    /// Only the workspace_run event can establish checker provenance.
    pub fn checker_problem(&self) -> Option<String> {
        match self {
            Self::LocalExecutor { outcome, .. } if !outcome.passed() => Some(outcome.description()),
            Self::Unknown { checker: true } => {
                Some("historical command evidence unavailable".into())
            }
            _ => None,
        }
    }

    pub fn is_unknown(&self) -> bool {
        matches!(
            self,
            Self::Unknown { .. }
                | Self::LocalExecutor {
                    outcome: ExecutionOutcome::Unknown { .. },
                    ..
                }
                | Self::VendorTool {
                    lifecycle: ToolLifecycle::Terminal {
                        outcome: ToolOutcome::Unknown { .. }
                    },
                    ..
                }
        )
    }

    pub fn exit_code(&self) -> Option<i32> {
        match self {
            Self::VendorTool {
                lifecycle:
                    ToolLifecycle::Terminal {
                        outcome:
                            ToolOutcome::Succeeded {
                                evidence: SuccessEvidence::VendorExitZero { .. },
                            },
                    },
                ..
            } => Some(0),
            Self::VendorTool {
                lifecycle:
                    ToolLifecycle::Terminal {
                        outcome:
                            ToolOutcome::Failed {
                                evidence: FailureEvidence::VendorExit { code, .. },
                            },
                    },
                ..
            } => Some(code.get()),
            Self::LocalExecutor { outcome, .. } => outcome.exit_code(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CheckTrace {
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub expected_commands: Vec<String>,
    pub checks: Vec<CheckResult>,
}

impl CheckTrace {
    pub fn passed(&self) -> bool {
        CheckResult::matches_commands(&self.checks, &self.expected_commands)
    }
}
