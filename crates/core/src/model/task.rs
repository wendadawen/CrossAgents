use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::exec::{ExecutionId, ExecutionOutcome, ExecutionReceipt};
use crate::handoff::Handoff;
use crate::ids::{AgentId, MessageId, RunId, TaskId};
use crate::state::TaskStatus;

/// Files a task may or may not touch, as glob patterns relative to the workspace root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Scope {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

/// The contract a worker is held to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TaskSpec {
    pub goal: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub interfaces: Vec<String>,
    /// Commands that must all succeed for the task to pass.
    #[serde(default)]
    pub acceptance: Vec<String>,
    #[serde(default)]
    pub references: Vec<String>,
    /// JSON Schema for the worker's structured result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_schema: Option<serde_json::Value>,
    /// The stage the task belongs to, if any: tasks of a
    /// later stage start only once every task of an earlier stage has ended, and the lead is
    /// woken when each stage's batch ends. `None` is no staging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub stage: Option<u32>,
    /// Where the work goes once this task is accepted: a
    /// step of the same run (a task key, `b` or `#b`), which the hub releases; or a teammate
    /// (a name), for whom the hub opens the next step and hands it over. `None` is no
    /// routing: the run moves on as it did before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub next: Option<String>,
    /// Where it goes back when it is sent back (`task_rework`, or a review that fails): a
    /// step of the same run, whose worker takes it again, or a teammate's name. `None`
    /// leaves it with its own worker, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub on_reject: Option<String>,
    /// How many times a review may send the task back to its worker before the lead decides. `None` is the default of 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub max_returns: Option<u32>,
}

impl TaskSpec {
    /// The most times a review sends the task back before the lead decides.
    pub(crate) const DEFAULT_MAX_RETURNS: u32 = 3;

    pub fn max_returns(&self) -> u32 {
        self.max_returns.unwrap_or(Self::DEFAULT_MAX_RETURNS)
    }
}

/// One task in a submitted plan. `key` is the planner's own short name for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PlannedTask {
    pub key: String,
    pub title: String,
    pub spec: TaskSpec,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Teammate (worker, by id), picked by model and who is idle; `None` means the run's worker.
    #[serde(default)]
    pub assignee: Option<AgentId>,
    /// Teammate (reviewer, by id) to review this task instead of the run's reviewer.
    #[serde(default)]
    pub reviewer: Option<AgentId>,
    /// `assignee` itself does the task, in a segment of its own on it. `true` (the default):
    /// in a new CLI session, starting from a clean context. `false`: in the conversation it
    /// has now.
    #[serde(default = "yes")]
    pub fresh: bool,
    /// With `fresh` false: restore `assignee` first when it is archived.
    #[serde(default)]
    pub restore: bool,
    /// Like `fresh`, for `reviewer`.
    #[serde(default = "yes")]
    pub reviewer_fresh: bool,
}

fn yes() -> bool {
    true
}

/// The result of one acceptance command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "CheckResultWire")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(as = "CheckResultWire"))]
pub struct CheckResult {
    pub command: String,
    #[serde(default)]
    pub execution_id: Option<ExecutionId>,
    #[serde(default)]
    pub outcome: ExecutionOutcome,
    /// Combined stdout and stderr, truncated.
    pub output: String,
}

impl CheckResult {
    pub fn new(command: String, receipt: ExecutionReceipt, output: String) -> Self {
        Self {
            command,
            execution_id: Some(receipt.id),
            outcome: receipt.outcome,
            output,
        }
    }

    pub fn passed(&self) -> bool {
        self.outcome.passed()
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.outcome.exit_code()
    }

    /// Every effective acceptance command ran and succeeded, in declaration order.
    pub fn matches_commands(checks: &[Self], commands: &[String]) -> bool {
        !commands.is_empty()
            && checks.len() == commands.len()
            && checks
                .iter()
                .zip(commands)
                .all(|(check, command)| check.passed() && &check.command == command)
    }
}

/// The result of one acceptance command.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
struct CheckResultWire {
    command: String,
    execution_id: Option<ExecutionId>,
    outcome: ExecutionOutcome,
    exit_code: Option<i32>,
    passed: bool,
    /// Combined stdout and stderr, truncated.
    output: String,
}

impl From<CheckResult> for CheckResultWire {
    fn from(result: CheckResult) -> Self {
        Self {
            exit_code: result.exit_code(),
            passed: result.passed(),
            command: result.command,
            execution_id: result.execution_id,
            outcome: result.outcome,
            output: result.output,
        }
    }
}

#[cfg(test)]
mod check_result_tests {
    use super::*;
    use crate::exec::{Completion, ExecutionPhase, RootExit, TreeDisposition, UnknownReason};

    #[test]
    fn historical_check_is_unknown_even_if_it_claimed_to_pass() {
        let old = serde_json::json!({
            "command": "check", "exit_code": 0, "passed": true, "output": "ok",
        });
        let result: CheckResult = serde_json::from_value(old).unwrap();
        assert_eq!(result.execution_id, None);
        assert_eq!(result.exit_code(), None);
        assert!(!result.passed());
        assert!(matches!(
            result.outcome,
            ExecutionOutcome::Unknown {
                reason: UnknownReason::EvidenceUnavailable,
                ..
            }
        ));
        let wire = serde_json::to_value(&result).unwrap();
        assert_eq!(wire["exit_code"], serde_json::Value::Null);
        assert_eq!(wire["passed"], false);
        assert_eq!(wire["outcome"]["kind"], "unknown");
    }

    #[test]
    fn contradictory_projection_cannot_override_execution_evidence() {
        let receipt = ExecutionReceipt::new(ExecutionOutcome::Started {
            pid: Some(42),
            root: RootExit::Exited { code: 0 },
            tree: TreeDisposition::Unknown,
            completion: Completion::Unknown {
                phase: ExecutionPhase::Drain,
                reason: UnknownReason::TreeFailure,
            },
        });
        let result = CheckResult::new("check".into(), receipt, String::new());
        let mut wire = serde_json::to_value(&result).unwrap();
        assert_eq!(wire["exit_code"], 0);
        assert_eq!(wire["passed"], false);
        wire["passed"] = true.into();
        wire["exit_code"] = 75.into();
        assert_eq!(serde_json::from_value::<CheckResult>(wire).unwrap(), result);
    }

    #[test]
    fn a_cancelled_execution_retains_its_root_exit_without_passing() {
        let receipt = ExecutionReceipt::new(ExecutionOutcome::Started {
            pid: Some(42),
            root: RootExit::Exited { code: 0 },
            tree: TreeDisposition::Terminated,
            completion: Completion::Cancelled {
                phase: ExecutionPhase::Running,
            },
        });
        let result = CheckResult::new("check".into(), receipt, String::new());
        assert_eq!(result.exit_code(), Some(0));
        assert!(!result.passed());
        assert!(result.outcome.description().contains("cancelled"));
        assert_eq!(
            serde_json::from_value::<CheckResult>(serde_json::to_value(&result).unwrap(),).unwrap(),
            result
        );
    }
}

fn deserialize_result<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// How badly one review finding hurts: P0 blocks the merge and must be fixed; P1 should be
/// fixed before the merge; P2 can follow it; P3 is a suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ReviewSeverity {
    P0,
    P1,
    P2,
    P3,
}

/// Whether the review lets the change merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Merge,
    MergeAfterFixes,
    DoNotMerge,
}

/// One problem a reviewer found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReviewFinding {
    /// `F1`, `F2`…: numbered by the hub per task, and kept across review rounds, so a finding
    /// and the worker's answer to it name the same thing.
    #[serde(default)]
    pub id: String,
    pub severity: ReviewSeverity,
    /// `0` (a guess) to `1` (certain).
    pub confidence: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Must be resolved (fixed, or answered as disputed) before the task is accepted. P0 and
    /// P1 are blocking unless the reviewer says otherwise.
    #[serde(default)]
    pub blocking: bool,
    /// What the finding rests on: the code, the spec or the check it comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    /// How to verify that it is fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
}

/// Where a worker stands on one finding of the last review (`task_complete.answers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum FindingStatus {
    Fixed,
    NotFixed,
    /// The worker thinks the finding is wrong: the lead decides.
    Disputed,
}

/// The worker's answer to one numbered finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FindingAnswer {
    /// The finding's id, `F1`…
    pub id: String,
    pub status: FindingStatus,
    #[serde(default)]
    pub note: String,
}

/// Checks that all passed on one commit ([`TaskReport::passed_on`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PassedChecks {
    pub sha: String,
    pub checks: Vec<CheckResult>,
}

/// The commit and contract to which the latest acceptance results belong.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VerificationReceipt {
    pub sha: String,
    pub spec: TaskSpec,
    pub commands: Vec<String>,
    pub reviewer: Option<AgentId>,
    pub reviewer_fresh: bool,
}

/// What is known about a task's outcome so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TaskReport {
    /// The worker's summary from `task_complete`.
    #[serde(default)]
    pub summary: Option<String>,
    /// Structured result supplied by the worker.
    #[cfg_attr(
        feature = "ts",
        ts(type = "import(\"./serde_json/JsonValue\").JsonValue | null")
    )]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_result"
    )]
    pub result: Option<serde_json::Value>,
    /// Latest acceptance results.
    #[serde(default)]
    pub checks: Vec<CheckResult>,
    /// `git diff --stat` of the task against the integration branch.
    #[serde(default)]
    pub diff_stat: Option<String>,
    /// Why the task failed, if it did.
    #[serde(default)]
    pub failure: Option<String>,
    /// Open question from the worker.
    #[serde(default)]
    pub question: Option<String>,
    /// The message that carried the open question to the issuer; a reply to it answers.
    #[serde(default)]
    pub question_message: Option<MessageId>,
    /// The reviewer's verdict notes.
    #[serde(default)]
    pub review: Option<String>,
    /// The reviewer's findings, most severe first (P0 before P1 before P2 before P3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<ReviewFinding>,
    /// The reviewer's conclusion; absent until the reviewer concludes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<ReviewVerdict>,
    /// What the issuer (or the person) wrote each time it sent the task back for rework.
    #[serde(default)]
    pub rework: Vec<String>,
    /// The verification this report answers: a fresh id each time the task enters
    /// `Verifying`. A report written for another one (a rework, or a later verification that
    /// started meanwhile) is dropped instead of overwriting it.
    #[serde(default)]
    pub verification: Option<String>,
    /// The commit the checks ran on. `task_accept` merges this one, and only this one.
    #[serde(default)]
    pub verified_sha: Option<String>,
    /// The last commit every check of the task passed on, and those results. Kept across a
    /// rework and a new report, unlike `checks`: a report on the same commit again (nothing
    /// changed since) takes these instead of running the same checks a second time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_on: Option<PassedChecks>,
    /// The hub restarted before the checks finished: nothing verified this report. Counted
    /// as a failure, so accepting it takes `force`.
    #[serde(default)]
    pub interrupted: bool,
    /// The task has no checks (`spec.acceptance` is empty), so nothing verified it.
    #[serde(default)]
    pub unchecked: bool,
    /// Why the issuer accepted it without a verification; also that it did.
    #[serde(default)]
    pub forced: Option<String>,
    /// The commit the open review reads: the verified commit it was opened on. A verdict for
    /// another commit, or a second one for the same round, is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub reviewed_sha: Option<String>,
    /// Review rounds opened on this task so far (1 for the first review).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub review_attempt: u32,
    /// Reviews that sent the task back to its worker, so far (checked against
    /// `TaskSpec::max_returns`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub review_returns: u32,
    /// The last number the hub gave a finding of this task: the next one is that plus one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub finding_seq: u32,
    /// The worker's answers to the findings of the last review, as its last report gave them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<FindingAnswer>,
    // Contract and effective commands used for these checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<VerificationReceipt>,
    // Task commit confirmed reachable from the integration branch before cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_sha: Option<String>,
    // Integration branch on which the merged commit was confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_base: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// How one run (attempt) of a task ended. A run ends when the worker's turn does; the task
/// does not: its issuer still decides what happens to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TaskRunOutcome {
    /// The worker's turn is in it: no end yet.
    Running,
    /// The worker reported the task done (`task_complete`).
    Reported,
    /// The worker asked a question (`task_ask`); a new run follows its answer.
    Asked,
    /// The worker said it cannot finish (`task_fail`).
    GaveUp,
    /// The turn ended without reporting anything.
    NoReport,
    /// The turn failed on something the platform can fix by trying again: offline, a
    /// timeout, a directory that could not be prepared, the network.
    Infrastructure,
    /// The turn failed where a retry does not help (auth, quota, model): the task stops
    /// and says why.
    AgentError,
    /// The turn failed and left its session unfit to carry on (context overflow): retried
    /// in a new session, in the same directory.
    SessionLost,
    /// The task was cancelled or dropped while this run was going.
    Cancelled,
}

/// One run (attempt) of a task, oldest first on [`Task::runs`]: when it started, when it
/// ended and how. A task may have several (a rework, a retry after a platform fault) and
/// ends when its issuer says so, not when a run does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TaskRun {
    /// 1-based: the task's first run is 1.
    pub index: u32,
    pub started_at: DateTime<Utc>,
    /// Absent while the run is going (see [`TaskRunOutcome::Running`]).
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    pub outcome: TaskRunOutcome,
    /// The worker it was handed to; a new one when its session was replaced.
    #[serde(default)]
    pub agent: Option<AgentId>,
    /// The message that started the turn, so an end-of-turn event can be told apart from a
    /// duplicate (and from the turn of another run).
    #[serde(default)]
    pub message: Option<MessageId>,
    /// Why it ended as it did, when that is more than the outcome says.
    #[serde(default)]
    pub note: Option<String>,
    /// The hub retried after this run failed: the run after it is that try.
    #[serde(default)]
    pub retried: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Task {
    pub id: TaskId,
    pub run_id: RunId,
    pub key: String,
    pub title: String,
    pub spec: TaskSpec,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Who created the task and decides on its result; the run's
    /// planner for tasks from a plan.
    #[serde(default)]
    pub issuer: Option<AgentId>,
    /// The worker agent currently on the task.
    #[serde(default)]
    pub assignee: Option<AgentId>,
    /// The reviewer agent while the task is in review.
    #[serde(default)]
    pub reviewer: Option<AgentId>,
    /// The teammate the task is for (the plan's `assignee`).
    #[serde(default)]
    pub worker_template: Option<AgentId>,
    /// The teammate that reviews the task (the plan's `reviewer`).
    #[serde(default)]
    pub reviewer_template: Option<AgentId>,
    /// How `worker_template` takes the task. The teammate itself does it, in a segment of
    /// its own life on this task: `true` (the default), in a new CLI session with a clean
    /// context; `false`, in the conversation it has now.
    #[serde(default = "yes")]
    pub worker_fresh: bool,
    /// With `worker_fresh` false: restore it first if it is archived.
    #[serde(default)]
    pub worker_restore: bool,
    /// Like `worker_fresh`, for `reviewer_template`.
    #[serde(default = "yes")]
    pub reviewer_fresh: bool,
    /// The CLI session the worker's segment on this task runs in: the teammate moved into the
    /// task's worktree in a new session (or took its own conversation there with
    /// `worker_fresh: false`), and this is that session's id once it started. Rework,
    /// answers and reminders rejoin it: the teammate is put back in the worktree with this
    /// session before they reach it. `None` before the session started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub worker_session: Option<String>,
    /// The same for the reviewer's segment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub reviewer_session: Option<String>,
    /// The model the person picked for this task when approving the plan: the worker runs
    /// on it for this segment only, and goes back to its own at the end. `None`: its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub model: Option<String>,
    /// The reasoning effort picked the same way (`low`, `medium`, `high`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub effort: Option<String>,
    pub status: TaskStatus,
    /// Attempts by the current worker.
    pub attempts: u32,
    /// Its runs (attempts), oldest first: one per hand-over and turn, with how each ended.
    /// A run ending is not the task ending.
    #[serde(default)]
    pub runs: Vec<TaskRun>,
    /// Reminders sent because the worker ended a turn without reporting.
    #[serde(default)]
    pub nudges: u32,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree: Option<PathBuf>,
    #[serde(default)]
    pub report: TaskReport,
    /// The task this one was split from (by a worker's `task_create`): it branches from the parent's
    /// branch and merges back into it.
    #[serde(default)]
    pub parent: Option<TaskId>,
    /// The assignee's latest one-line progress (`task_progress`).
    #[serde(default)]
    pub progress: Option<String>,
    /// Each time the task changed hands, oldest first.
    #[serde(default)]
    pub handoffs: Vec<Handoff>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Task {
    pub fn record_verification_receipt(
        &mut self,
        sha: String,
        commands: Vec<String>,
        reviewer: Option<AgentId>,
    ) {
        self.report.receipt = Some(VerificationReceipt {
            sha,
            spec: self.spec.clone(),
            commands,
            reviewer,
            reviewer_fresh: self.reviewer_fresh,
        });
    }

    pub fn receipt_matches(&self, sha: &str, reviewer: Option<AgentId>) -> bool {
        !sha.is_empty()
            && self.report.receipt.as_ref().is_some_and(|receipt| {
                receipt.sha == sha
                    && receipt.spec == self.spec
                    && receipt.reviewer == reviewer
                    && receipt.reviewer_fresh == self.reviewer_fresh
            })
    }

    pub fn invalidate_acceptance(&mut self) {
        self.report.verification = None;
        self.report.verified_sha = None;
        self.report.receipt = None;
        self.report.passed_on = None;
        self.report.checks.clear();
        self.report.diff_stat = None;
        self.report.unchecked = false;
        self.report.interrupted = false;
        self.report.verdict = None;
        self.report.reviewed_sha = None;
        self.report.review = None;
    }

    /// The agent that decides on the task: its issuer, else the run's planner.
    pub fn issuer_or(&self, planner: AgentId) -> AgentId {
        self.issuer.unwrap_or(planner)
    }
}
