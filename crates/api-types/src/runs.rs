use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::AttachmentUpload;
use crossagents_core::{Agent, CheckResult};

mod trace;
mod usage;

pub use trace::{
    CheckTrace, CommandTrace, CommandTraceEvidence, DispatchTrace, LaneMark, LaneMarkKind,
    LaneTrace, McpExecutionTrace, McpRequestTrace, RunTrace, Spent, StatusTrace, TaskTrace,
    TurnTrace,
};
pub use usage::{UsageGroup, UsageResponse, UsageRow};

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
