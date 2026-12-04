use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::AttachmentUpload;
use crossagents_core::exec::{ExecutionId, ExecutionOutcome};
use crossagents_core::tool_lifecycle::{
    FailureEvidence, McpExecutionKey, McpRequestKey, SuccessEvidence, ToolCallKey, ToolLifecycle,
    ToolOutcome,
};
use crossagents_core::{Agent, AgentId, CheckResult, Handoff, MessageId, StopReason};

/// Checks rerun in the person's directory after applying merged files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApplyRerun {
    pub results: Vec<CheckResult>,
    pub error: Option<String>,
}

/// Starts a run. Agents are given by name or id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateRunRequest {
    pub request: String,
    #[serde(default)]
    pub title: Option<String>,
    pub planner: String,
    /// Omitted retains the existing adaptive lead selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fresh: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore: bool,
    /// Template for workers. Omitted: the lead's own model, cloned.
    #[serde(default)]
    #[ts(optional)]
    pub worker: Option<String>,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default)]
    pub auto_approve: bool,
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// The team, by name; exactly these (plus the worker and reviewer). Omitted: just the
    /// default worker.
    #[serde(default)]
    pub team: Option<Vec<String>>,
    /// The person's shared worker permission for the new work group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_permission: Option<crossagents_core::driver::TeamPermission>,
    /// How much the run may do without a person; the hub's defaults when omitted.
    /// `auto_approve: true` still means `plan_approval: auto`.
    #[serde(default)]
    #[ts(optional)]
    pub policy: Option<crossagents_core::RunPolicy>,
    /// Where the lead works: in the person's own directory
    /// (`in_place`), or in a checkout the hub makes (the default). A directory outside
    /// version control gets one in place whatever this says.
    #[serde(default)]
    #[ts(optional)]
    pub lead_place: Option<crossagents_core::LeadPlace>,
    /// Files that come with the request (screenshots, specs), handed to the lead with its
    /// kickoff; the same limits as [`crate::agents::SendMessageRequest::attachments`].
    #[serde(default)]
    #[ts(optional)]
    pub attachments: Option<Vec<AttachmentUpload>>,
}

/// Starts a round in an existing work group from the person's request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StartWorkRoundRequest {
    pub request: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentUpload>,
}

/// A workspace session; availability is advisory and can change before use.
/// Only the atomic claim_agent insertion provides exclusion; chat does not claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionCandidate {
    pub agent: Agent,
    #[serde(default)]
    pub unguarded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unusable: Option<String>,
    pub state: String,
    pub busy_with: Option<String>,
    pub last_execution: Option<String>,
    /// Whether the session can be selected; archived sessions can be selected with restore: true.
    pub can_use: bool,
    /// busy and cannot_move block use; archived requires restore: true; null needs no action.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListSessionCandidatesResponse {
    pub sessions: Vec<SessionCandidate>,
}

/// `GET /v1/runs/{key}/diff`: a unified diff and what it compares.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChangesResponse {
    /// What the changes are compared with: the task's base branch, or the run's base.
    pub base: String,
    /// The task's or the run's branch.
    pub head: String,
    pub diff: String,
    /// The diff was longer than the hub hands out at once and was cut.
    pub truncated: bool,
}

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

/// `POST /v1/runs/{key}/land`; merge when `mode` is omitted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LandRequest {
    #[serde(default)]
    #[ts(optional)]
    pub mode: Option<crossagents_core::LandMode>,
}

/// `POST /v1/runs/{key}/policy`: a person changes how an already started run continues by
/// itself, or hands its allowance out again. Absent fields keep
/// what the run has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateRunPolicyRequest {
    /// Absent: automatic continuation stays as the run has it.
    #[serde(default)]
    #[ts(optional)]
    pub continuation: Option<ContinuationUpdate>,
    /// Put the allowance back: `attempts` to zero, so a run whose wakeups ran out is woken
    /// again (and tells the person once more when the new allowance runs out). Default
    /// false.
    #[serde(default)]
    pub reset_attempts: bool,
    /// Absent: keep it. Whether a plan (the next one, and a re-plan of this run) waits for the
    /// person; `auto` also lets questions fall back to their default after the ask timeout,
    /// `required` lets them wait. A plan already waiting stays waiting. The next round of a
    /// work group starts from this run's policy, so the change carries on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_approval: Option<crossagents_core::PlanApproval>,
    /// Absent: keep it. Who lands the result; a run already landed is not touched, and the
    /// change holds for the rounds after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub land: Option<crossagents_core::LandPolicy>,
}

/// `GET /v1/search/sessions`: full-text matches across user inputs, assistant replies and topics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchSessionsResponse {
    pub query: String,
    pub hits: Vec<crossagents_core::SessionSearchHit>,
}

/// Automatic continuation for a run that is already going: on or off, and its limits. The
/// cap is for the whole run, not per task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContinuationUpdate {
    /// `false` stops the wakeups — the run itself carries on untouched; `true` starts them.
    pub enabled: bool,
    /// Absent: the cap the run had, or the default (3) when it had none.
    #[serde(default)]
    #[ts(optional)]
    pub max_attempts: Option<u32>,
    /// Absent: the interval the run had, or the default (60 seconds).
    #[serde(default)]
    #[ts(optional)]
    pub interval_seconds: Option<u32>,
}

/// `POST /v1/runs/{key}/finish`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FinishRequest {
    #[serde(default)]
    #[ts(optional)]
    pub summary: Option<String>,
}

/// `DELETE /v1/runs/{key}?branches=&force=`: what the delete cleaned
/// up, and what it could not. The run itself is gone either way.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DeleteRunResponse {
    /// The sessions the run still held, by name. None is deleted.
    pub agents: DeletedRunAgents,
    /// The directories that went: the run's checkout, its tasks', and the build directory
    /// they shared.
    pub worktrees: Vec<String>,
    pub branches: Vec<String>,
    /// What could not be cleaned up, and why.
    pub warnings: Vec<String>,
}

/// What became of the sessions a deleted run still held. Those that took part in it and are
/// no longer its (gone home, archived, or working for another run) are not listed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DeletedRunAgents {
    /// Agents working for it themselves, back in their workspace.
    pub returned: Vec<String>,
    /// Execution sessions it started (a lead copied for it, say), archived; they can be
    /// restored.
    pub archived: Vec<String>,
}

/// `POST /v1/works/{id}/title`: the group's new title, trimmed by the hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RenameWorkRequest {
    pub title: String,
}

/// `POST /v1/works/{id}/archive`: archive the work group (and its lead/recruits) or restore it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArchiveWorkRequest {
    pub archived: bool,
}

/// `PUT /v1/works/{id}/team`: the whole team of the work group, in order. Each teammate does
/// one task at a time, so its size is how many tasks run at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateWorkTeamRequest {
    /// Agent ids or names. At least one; not the group's lead; not archived.
    pub members: Vec<String>,
    /// The default worker: used when it is a member, else the current one if still a member,
    /// else the first member.
    #[serde(default)]
    #[ts(optional)]
    pub worker: Option<String>,
}

/// `PUT /v1/works/{id}/team-permission`: the person's common worker permission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateWorkPermissionRequest {
    /// Null explicitly chooses to follow the round policy. The field is required.
    #[serde(deserialize_with = "Option::deserialize")]
    #[ts(type = "import('./PermissionPolicy').PermissionPolicy | null")]
    pub permission: Option<crossagents_core::PermissionPolicy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListWorksResponse {
    pub works: Vec<crossagents_core::Work>,
}

/// Live execution of an unfinished run or task, independent of its durable lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionActivity {
    Working,
    Retrying,
    WaitingHuman,
    Stalled,
}

/// One round's place in its work. The number stays when the round is deleted, so a later
/// round does not reuse it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkRound {
    pub run_id: crossagents_core::RunId,
    /// 1-based place in the work, oldest first (`created_at`, then run id).
    pub round: u32,
    /// The run is gone. The place stays so later rounds keep their numbers.
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub activity: Option<ExecutionActivity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkDetail {
    pub work: crossagents_core::Work,
    pub runs: Vec<crossagents_core::Run>,
    /// What the work group's rounds left behind, including the ones since deleted
    /// (`RunHistory.deleted`): the work's history outlives its runs.
    #[serde(default)]
    pub history: Vec<crossagents_core::RunHistory>,
    /// Every round of this work, oldest first, including deleted ones. This is the
    /// round number the conversation and the picker both use.
    #[serde(default)]
    pub rounds: Vec<WorkRound>,
}

/// `GET /v1/history`: what runs left in a workspace, including the ones since deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListHistoryResponse {
    pub history: Vec<crossagents_core::RunHistory>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListRunsResponse {
    pub runs: Vec<crossagents_core::Run>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunDetail {
    pub run: crossagents_core::Run,
    /// Authoritative 1-based round number. Ungrouped runs are round 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub round: Option<u32>,
    pub tasks: Vec<crossagents_core::Task>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub activity: Option<ExecutionActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_activity: Option<std::collections::BTreeMap<crossagents_core::TaskId, ExecutionActivity>>,
    /// Current verification evidence for tasks with passing checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_verification: Option<std::collections::BTreeMap<crossagents_core::TaskId, crossagents_core::model::TaskVerification>>,
}

/// What the person settles with the approval. Every field is
/// optional; an empty body approves the plan as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApproveRunRequest {
    /// Replaces the run's policy from here on (how much it does without you, its caps).
    #[serde(default)]
    pub policy: Option<crossagents_core::RunPolicy>,
    /// Who works on each task, by task key: a worker's name or id, or `null` for the run's
    /// default worker. Tasks left out keep the plan's choice.
    #[serde(default)]
    #[ts(type = "Record<string, string | null> | null")]
    pub assignees: Option<std::collections::BTreeMap<String, Option<String>>>,
    /// The model and reasoning effort picked for single tasks, by task key. They are written
    /// on the task and apply to the teammate's segment on it only: when the task ends the
    /// teammate is back on its own model and effort. Nobody is created for a pick; a task's
    /// assignee is a teammate of the work group's team (or its Leader).
    #[serde(default)]
    pub overrides: Option<std::collections::BTreeMap<String, TaskModelPick>>,
}

/// What the person picked for one task at approval ([`ApproveRunRequest::overrides`]); an
/// empty field leaves the teammate's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskModelPick {
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RejectRunRequest {
    pub reason: String,
}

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
