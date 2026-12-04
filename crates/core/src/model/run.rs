use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::continuation::ContinuationState;
use super::task::{CheckResult, PlannedTask};
use crate::ids::{AgentId, RunId, WorkId};
use crate::policy::{PlanApproval, RunPolicy};
use crate::state::TaskStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Planning,
    AwaitingApproval,
    Running,
    /// Stopped for a person's decision (e.g. the budget ran out); resumes or is cancelled.
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    /// Adding a terminal status here means adding it to the `runs_one_open_per_work` index
    /// too: it spells the same three out in SQL (`crates/store-sqlite/migrations/0001_init.sql`).
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// How a run is carried out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunConfig {
    /// The default worker: the teammate a task goes to when the plan names nobody. It does
    /// the task itself, in a segment of its own life.
    pub worker: AgentId,
    /// Reviews each verified diff before it is merged.
    #[serde(default)]
    pub reviewer: Option<AgentId>,
    /// Dispatch without waiting for a human to approve the plan.
    #[serde(default)]
    pub auto_approve: bool,
    /// Attempts a task gets before it stalls for its issuer to decide.
    pub max_attempts: u32,
    /// Teammates the planner may assign tasks to (workers) or have them reviewed by
    /// (reviewers), by model and who is idle. Always includes `worker` and `reviewer`.
    #[serde(default)]
    pub team: Vec<AgentId>,
    /// How much the run may do without a person.
    #[serde(default)]
    pub policy: RunPolicy,
}

impl RunConfig {
    /// Whether the plan starts without a person's approval.
    pub fn auto_approves(&self) -> bool {
        self.auto_approve || self.policy.plan_approval == PlanApproval::Auto
    }

    pub const DEFAULT_MAX_ATTEMPTS: u32 = 3;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Run {
    /// The conversation that proposed this work; its independent lead is `planner`.
    #[serde(default)]
    pub origin_chat_id: Option<AgentId>,
    #[serde(default)]
    pub work_id: Option<WorkId>,
    #[serde(default)]
    pub continuation: Option<Box<ContinuationState>>,
    pub id: RunId,
    pub title: String,
    /// What the human asked for.
    pub request: String,
    pub planner: AgentId,
    pub status: RunStatus,
    pub config: RunConfig,
    /// The repository the run works on (the planner's directory).
    pub repo: PathBuf,
    /// Branch the run started from.
    pub base_branch: String,
    /// Integration branch that collects every merged task. Empty when the run works in the
    /// person's own directory: there is no branch of the hub's there.
    pub branch: String,
    /// Where the lead works, whether the workspace is versioned, who owns it and whether it
    /// is kept afterwards.
    pub mode: RunMode,
    /// Why the run failed or was cancelled, or the last plan rejection.
    #[serde(default)]
    pub note: Option<String>,
    /// The submitted plan; tasks are created from it on approval.
    #[serde(default)]
    pub plan: Vec<PlannedTask>,
    /// What to know about the lead: set when it is a copy of the agent picked, without that
    /// agent's conversation (its driver cannot resume a session elsewhere).
    #[serde(default)]
    pub lead_note: Option<String>,
    /// Receipt of a local merge/squash or creation of a pull request.
    #[serde(default)]
    pub landed: Option<Landing>,
    /// The lead's closing summary (`run_finish`).
    #[serde(default)]
    pub summary: Option<String>,
    /// The project's run checks (`crossagents.toml`), as they last ran before the lead
    /// landed or finished the run.
    #[serde(default)]
    pub checks: Vec<CheckResult>,
    /// Effective check commands recorded when the checks started. Legacy absence is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_expected: Option<Vec<String>>,
    /// Whether those checks verified the run; none yet when nothing called for them.
    #[serde(default)]
    pub checks_state: Option<ChecksState>,
    /// What those checks ran on, for a run whose lead works in the person's own directory:
    /// a fingerprint of the directory's content at that moment. When
    /// the content changed since, the result is about other content and does not count
    /// either way. Absent when nothing was checked, or for a run with a checkout of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_snapshot: Option<String>,
    /// The commit those checks ran on, for a run whose checks ran in a checkout with commits: when they all passed and the checkout is still at that
    /// commit, landing or finishing does not run them again. Absent when nothing was checked,
    /// or the content had no commit to stand for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_commit: Option<String>,
    /// The round ended with no net Git changes awaiting landing.
    #[serde(default)]
    pub nothing_to_land: bool,
    /// Durable delivery observation, refreshed by the Hub when projecting this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<RunDelivery>,
    /// When the round entered its current human decision. Missing on older rows is unknown.
    #[serde(default)]
    pub pending_since: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Where the lead works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LeadPlace {
    /// In the person's own directory, with the session, branch and staging area as they are.
    InPlace,
    /// In the run's own checkout, which the hub made and may remove.
    Worktree,
}

/// Whether the workspace is under version control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceVcs {
    Git,
    /// No repository: nothing to snapshot, branch, diff or roll back to.
    None,
}

/// Whose directory the workspace is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOwner {
    /// The person's: the hub never deletes it, and never commits into it.
    Person,
    /// Made and kept by the hub (`<worktrees>/<run>/…`).
    Hub,
}

/// What becomes of the workspace once the run has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    /// Kept for the person and for the lead's session (the default, and all there is yet).
    Keep,
    /// Goes once the run ended and nothing is using it.
    Cleanup,
}

/// The four layers of how a run is carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunMode {
    /// Where the lead works.
    pub lead: LeadPlace,
    /// Whether the workspace is a git repository.
    pub vcs: WorkspaceVcs,
    /// Whose it is.
    pub owner: WorkspaceOwner,
    /// What happens to it after the run.
    pub retain: Retention,
}

impl RunMode {
    /// A run in the person's own directory (a lead that works there), versioned or not.
    pub fn in_place(vcs: WorkspaceVcs) -> Self {
        Self {
            lead: LeadPlace::InPlace,
            vcs,
            owner: WorkspaceOwner::Person,
            retain: Retention::Keep,
        }
    }

    /// A run with a checkout of its own.
    pub fn worktree() -> Self {
        Self {
            lead: LeadPlace::Worktree,
            vcs: WorkspaceVcs::Git,
            owner: WorkspaceOwner::Hub,
            retain: Retention::Keep,
        }
    }
}

impl Run {
    /// An open round kept for discussion at the person's explicit request.
    pub fn is_waiting_for_user(&self) -> bool {
        matches!(self.status, RunStatus::Planning | RunStatus::Running)
            && self.continuation.as_deref().is_some_and(ContinuationState::is_waiting_for_user)
    }

    /// A local landing receipt proves the base received the round's work.
    pub fn merged_into_base(&self) -> bool {
        self.landed.as_ref().is_some_and(|landing| matches!(landing.mode, LandMode::Merge | LandMode::Squash))
    }

    /// Whether the person has a landing decision under the existing policy.
    pub fn awaits_landing(&self) -> bool {
        matches!(self.status, RunStatus::Completed | RunStatus::Failed)
            && self.delivery.as_ref().is_some_and(RunDelivery::awaits_landing)
    }

    /// How the run is carried out.
    pub fn mode(&self) -> RunMode {
        self.mode
    }

    /// The lead works in the person's own directory, not in a checkout the hub made.
    pub fn leads_in_place(&self) -> bool {
        self.mode().lead == LeadPlace::InPlace
    }

    /// The workspace is a git repository (its own, or the person's).
    pub fn versioned(&self) -> bool {
        self.mode().vcs == WorkspaceVcs::Git
    }

    /// The lead works in a checkout of the run's own: its edits are committed on a branch
    /// and landed, and it is the hub's directory to remove.
    pub fn works_in_checkout(&self) -> bool {
        self.versioned() && !self.leads_in_place()
    }
}

/// A persistent workspace containing successive runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Work {
    pub id: WorkId,
    pub title: String,
    pub repo: PathBuf,
    pub lead: AgentId,
    /// The group's team, in order: what every round starts with and what a conversation's
    /// recruits join. The default worker and rounds' own settings stay in `run.config`.
    pub team: Vec<AgentId>,
    /// The person's shared worker policy. None means a legacy or initially mixed roster
    /// has no recorded common selection. A chosen Default follows the run policy.
    #[serde(default)]
    pub team_permission: Option<crate::driver::TeamPermission>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set while the work group is archived; restoring clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub archived_at: Option<DateTime<Utc>>,
}

/// Whether the project's checks verified a run: no results is
/// not a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ChecksState {
    /// The project declares none: nothing was verified.
    NotConfigured,
    /// None of the `declared` checks covers what the run changed: nothing was verified.
    NotApplicable { declared: u32 },
    /// They ran; `checks` has how they went.
    Ran,
}

/// The Hub's delivery observation, independently of the round's lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RunDeliveryState {
    Unknown,
    NoChanges,
    Pending,
    Merged,
    Squashed,
    PrOpened,
    InPlace,
}

/// Local configured check evidence for the version represented by a delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RunVerification {
    Verified,
    Stale,
    Unverified,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunDelivery {
    pub state: RunDeliveryState,
    /// Integration branch, landing commit, PR URL or in-place directory.
    pub reference: Option<String>,
    /// Actual target branch, which may differ from the preceding round's branch.
    pub target: Option<String>,
    /// Full current commit or content snapshot, when available.
    pub version: Option<String>,
    pub verification: RunVerification,
}

impl RunDelivery {
    pub fn awaits_landing(&self) -> bool {
        self.state == RunDeliveryState::Pending
    }
}

/// How a run's branch is brought into its base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LandMode {
    /// A merge commit on the base branch.
    Merge,
    /// One commit with all of the run's changes.
    Squash,
    /// A pull request from the run branch (needs a remote and the `gh` CLI).
    Pr,
}

impl LandMode {
    pub fn delivery_state(self) -> RunDeliveryState {
        match self {
            Self::Merge => RunDeliveryState::Merged,
            Self::Squash => RunDeliveryState::Squashed,
            Self::Pr => RunDeliveryState::PrOpened,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Landing {
    pub mode: LandMode,
    /// Who landed it: the lead's name, or "person".
    pub by: String,
    /// The commit on the base branch (merge, squash) or the pull request's URL (pr).
    pub reference: String,
    pub at: DateTime<Utc>,
}

/// What a run left behind in its workspace, kept after the run itself was deleted: a run is
/// hard-deleted, its history is not. Written when the run ends and again when it lands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RunHistory {
    pub run_id: RunId,
    /// The work group the run was a round of.
    #[serde(default)]
    pub work_id: Option<WorkId>,
    /// The repository the run worked on: the history is kept per workspace.
    pub repo: PathBuf,
    pub title: String,
    #[serde(default)]
    pub request: String,
    pub status: RunStatus,
    /// The lead's closing summary, when it gave one.
    #[serde(default)]
    pub summary: Option<String>,
    /// Why the run failed or was cancelled, or the last plan rejection.
    #[serde(default)]
    pub note: Option<String>,
    pub base_branch: String,
    pub branch: String,
    /// How the run's result reached the base branch, once it did.
    #[serde(default)]
    pub landed: Option<Landing>,
    /// Its tasks as they ended: key, title, who did it, and how it ended.
    #[serde(default)]
    pub tasks: Vec<HistoryTask>,
    /// The commits the merged tasks brought into the run branch, in merge order.
    #[serde(default)]
    pub merged_commits: Vec<String>,
    pub created_at: DateTime<Utc>,
    /// When the run reached a terminal state; later writes keep the first one.
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    /// The run itself is gone (deleted); the record stays, read-only.
    #[serde(default)]
    pub deleted: bool,
}

/// One round as the store knows it now: which work it belongs to, and when it was created.
///
/// This is not the `work_id` frozen on `run.created`. That event is written before a run
/// without a group is placed in one, and it is never rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundSeat {
    pub run_id: RunId,
    pub work_id: WorkId,
    pub created_at: DateTime<Utc>,
}

/// Where a round sits in its work. `round` is 1-based and does not move when another
/// round of the same work is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundPlace {
    pub work_id: WorkId,
    pub round: u32,
}

/// The seats that decide round order: every live run that is in a work, plus a deleted
/// run's history when the run itself is gone. A history row for a run that still exists
/// is ignored, and so is a run that was never placed in a work.
pub fn seats_of(runs: &[Run], history: &[RunHistory]) -> Vec<RoundSeat> {
    let mut seen = HashSet::new();
    let mut seats = Vec::new();
    for run in runs {
        if !seen.insert(run.id) {
            continue;
        }
        let Some(work_id) = run.work_id else {
            continue;
        };
        seats.push(RoundSeat {
            run_id: run.id,
            work_id,
            created_at: run.created_at,
        });
    }
    for entry in history {
        if !entry.deleted || seen.contains(&entry.run_id) {
            continue;
        }
        let Some(work_id) = entry.work_id else {
            continue;
        };
        seen.insert(entry.run_id);
        seats.push(RoundSeat {
            run_id: entry.run_id,
            work_id,
            created_at: entry.created_at,
        });
    }
    seats
}

/// Numbers each work's seats from 1 in `(created_at, run_id)` order. The first seat for a
/// run id wins when the same run is listed twice.
pub fn round_places(seats: &[RoundSeat]) -> HashMap<RunId, RoundPlace> {
    let mut by_run = HashMap::new();
    for seat in seats {
        by_run.entry(seat.run_id).or_insert(*seat);
    }
    let mut by_work: HashMap<WorkId, Vec<RoundSeat>> = HashMap::new();
    for seat in by_run.into_values() {
        by_work.entry(seat.work_id).or_default().push(seat);
    }
    let mut places = HashMap::new();
    for (work_id, mut group) in by_work {
        group.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.run_id.cmp(&b.run_id))
        });
        for (index, seat) in group.into_iter().enumerate() {
            places.insert(
                seat.run_id,
                RoundPlace {
                    work_id,
                    round: u32::try_from(index + 1).unwrap_or(u32::MAX),
                },
            );
        }
    }
    places
}

/// One task as a workspace's history keeps it (`RunHistory.tasks`): the name and model of who
/// did it, not the id, because the agents may be gone by the time the history is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct HistoryTask {
    pub key: String,
    pub title: String,
    /// The worker's name: whoever the task was assigned to.
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub status: TaskStatus,
}

#[cfg(test)]
mod round_order_tests {
    use std::path::PathBuf;

    use chrono::{DateTime, Utc};

    use crate::ids::AgentId;
    use crate::policy::RunPolicy;

    use super::*;

    fn rid(n: u8) -> RunId {
        format!("00000000-0000-7000-8000-00000000000{n}")
            .parse()
            .unwrap()
    }

    fn wid() -> WorkId {
        "00000000-0000-7000-8000-0000000000aa".parse().unwrap()
    }

    fn at(sec: u32) -> DateTime<Utc> {
        format!("2026-12-01T00:00:{sec:02}Z").parse().unwrap()
    }

    fn seat(n: u8, sec: u32) -> RoundSeat {
        RoundSeat {
            run_id: rid(n),
            work_id: wid(),
            created_at: at(sec),
        }
    }

    #[test]
    fn numbers_one_work_by_time_then_id_and_keeps_a_deleted_place() {
        let places = round_places(&[seat(1, 0), seat(3, 1), seat(2, 1)]);
        assert_eq!(places[&rid(1)].round, 1);
        assert_eq!(places[&rid(2)].round, 2);
        assert_eq!(places[&rid(3)].round, 3);
        assert_eq!(places[&rid(3)].work_id, wid());
    }

    #[test]
    fn the_first_seat_for_a_run_wins() {
        let places = round_places(&[seat(1, 0), seat(1, 9), seat(2, 1)]);
        assert_eq!(places[&rid(1)].round, 1);
        assert_eq!(places[&rid(2)].round, 2);
    }

    fn bare_run(id: RunId, work_id: Option<WorkId>, created_at: DateTime<Utc>) -> Run {
        let who = AgentId::new();
        Run {
            origin_chat_id: None,
            work_id,
            continuation: None,
            id,
            title: "round".into(),
            request: "do it".into(),
            planner: who,
            status: RunStatus::Cancelled,
            config: RunConfig {
                worker: who,
                reviewer: None,
                auto_approve: false,
                max_attempts: 3,
                team: Vec::new(),
                policy: RunPolicy::default(),
            },
            repo: PathBuf::from("/repo"),
            base_branch: "main".into(),
            branch: String::new(),
            mode: RunMode::in_place(WorkspaceVcs::None),
            note: None,
            plan: Vec::new(),
            lead_note: None,
            landed: None,
            summary: None,
            checks: Vec::new(),
            checks_state: None,
            checks_snapshot: None,
            checks_commit: None,
            nothing_to_land: false,
            checks_expected: None,
            delivery: None,
            pending_since: None,
            created_at,
            updated_at: created_at,
        }
    }

    fn history(
        id: RunId,
        work_id: Option<WorkId>,
        created_at: DateTime<Utc>,
        deleted: bool,
    ) -> RunHistory {
        RunHistory {
            run_id: id,
            work_id,
            repo: PathBuf::from("/repo"),
            title: "round".into(),
            request: String::new(),
            status: RunStatus::Cancelled,
            summary: None,
            note: None,
            base_branch: "main".into(),
            branch: String::new(),
            landed: None,
            tasks: Vec::new(),
            merged_commits: Vec::new(),
            created_at,
            ended_at: Some(created_at),
            deleted,
        }
    }

    #[test]
    fn a_live_run_outranks_its_history_and_a_deleted_round_keeps_its_seat() {
        let work = wid();
        let runs = vec![
            bare_run(rid(1), Some(work), at(0)),
            bare_run(rid(3), Some(work), at(2)),
            bare_run(rid(4), None, at(3)),
        ];
        let history = vec![
            history(rid(1), Some(work), at(8), false),
            history(rid(2), Some(work), at(1), true),
            history(rid(4), Some(work), at(3), true),
        ];
        let places = round_places(&seats_of(&runs, &history));
        assert_eq!(places[&rid(1)].round, 1);
        assert_eq!(places[&rid(2)].round, 2);
        assert_eq!(places[&rid(3)].round, 3);
        assert!(!places.contains_key(&rid(4)));
    }
}
