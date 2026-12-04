//! Runs and their tasks: the hub keeps the mechanics — plans, worktrees,
//! dispatch once dependencies are merged, state, records — and the agents decide. A task's
//! issuer checks, accepts, reworks or drops it with the task tools (`tasks.rs`).
//!
//! Every state change of a run happens under that run's lock. Long work (agent turns,
//! acceptance commands) happens outside it; messages to agents are delivered in the
//! background so a slow agent start never blocks the run.

mod cancel;
mod create;
mod plan;
mod schedule;
mod team;
mod watch_loop;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use chrono::Utc;
use crossagents_core::{
    Agent, AgentId, Attachment, CoreError, Envelope, EventBus, EventKind, LeadPlace,
    MessageSource, Run, RunConfig, RunId, RunPolicy, RunStatus, Store, Task, TaskId, TaskStatus,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::host::AgentHost;
use crate::verify::{ShellVerifier, Verifier};
use crate::workspace::{GitWorkspaces, InPlaceWorkspaces, WorkspaceProvider, worktree_path};

pub(crate) use schedule::{first_line, renew_for_round, worker_session};

pub struct OrchestratorConfig {
    /// Root for run and task worktrees.
    pub worktrees: PathBuf,
    /// Where the executor's lock files live, `<home>/locks`: the
    /// checks the hub runs in a worktree hold its resources before they start (§6).
    pub locks: PathBuf,
    /// Common user-tool directories (`~/.cargo/bin`, nvm, Homebrew, …) that a desktop-launched
    /// hub's `PATH` lacks. Appended, when they exist, to the `PATH` the checks and setup run
    /// with, after the hub's own `PATH` (`workspace::worktree_env`).
    pub tool_dirs: Vec<PathBuf>,
    /// Soft budget for all build output under `worktrees` (`workspace::build_cache_size`):
    /// what nothing uses is reclaimed; what is in use is kept and only warned about.
    pub build_cache_limit: u64,
}

/// `build_cache_limit` unless the hub's configuration says otherwise.
///
/// Each worktree builds into its own directory (`<run>/targets/<tree>`), so a run with a team
/// of three holds up to four of them.
/// Measured on this workspace with an empty target: `cargo check --workspace` takes 32s and
/// 646 MB, a full `cargo test --workspace --no-run` 68s and 10 GB (debug info and every test
/// binary). Four trees of a run are therefore up to ~40 GB, so 120 GB leaves about three runs
/// in flight before the warning, which deletes nothing that is in use.
pub const DEFAULT_BUILD_CACHE_LIMIT: u64 = 120 << 30;

/// Everything needed to start a run.
#[derive(Debug, Clone)]
pub struct NewRun {
    pub request: String,
    pub title: Option<String>,
    pub planner: AgentId,
    pub config: RunConfig,
    /// A new work group's explicit worker policy, when provided by the person.
    /// Existing work groups use their stored policy.
    pub team_permission: Option<crossagents_core::driver::TeamPermission>,
    /// The repository the run works in; `None` is the planner's own directory.
    pub repo: Option<PathBuf>,
    /// The branch the run's branch starts from and lands on; `None` is the repository's
    /// current branch.
    pub base_branch: Option<String>,
    /// Where the lead works. A directory outside version control
    /// gets one in place whatever this says: there is no checkout to make.
    pub lead_place: LeadPlace,
    /// Files that came with the request, already stored; they go with the lead's kickoff.
    pub attachments: Vec<Attachment>,
}

/// Why a session cannot be picked as it is. `Archived` is not a refusal: such a session
/// works once `restore` brings it back, which is what tells `can_use` apart from `reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotReady {
    /// Held by a run, so nothing else may take it.
    Busy,
    /// Its driver cannot resume the session in another directory, and this workspace's runs
    /// work in a worktree.
    CannotMove,
    /// Out of the lists, its conversation kept: usable with `restore`.
    Archived,
}

impl NotReady {
    pub fn word(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::CannotMove => "cannot_move",
            Self::Archived => "archived",
        }
    }

    /// Whether picking the session can still work. Only `Archived` can.
    pub(crate) fn can_use(self) -> bool {
        matches!(self, Self::Archived)
    }
}

/// Advisory availability of a session in a workspace.
pub struct SessionCandidate {
    pub agent: Agent,
    pub state: String,
    pub busy_with: Option<String>,
    pub last_execution: Option<String>,
    pub reason: Option<NotReady>,
}

impl SessionCandidate {
    /// Whether the session can be picked; an archived one can, with `restore`.
    pub fn can_use(&self) -> bool {
        self.reason.is_none_or(NotReady::can_use)
    }
}

/// What the person settles when approving a plan; absent fields
/// keep what the run started with.
#[derive(Debug, Clone, Default)]
pub struct Approval {
    pub policy: Option<RunPolicy>,
    /// Who works on each task, by task key: a worker of the run's team, or `None` for the
    /// run's default. Nobody is created for it.
    pub assignees: Vec<(String, Option<AgentId>)>,
    /// The model and reasoning effort the person picked for single tasks, by task key. They
    /// are written on the task and apply to its segment only: the teammate goes back to its
    /// own model and effort when the task ends.
    pub overrides: Vec<(String, TaskOverride)>,
}

/// What the person picked for one task when approving: the model and the reasoning effort its
/// worker runs on during the task's segment. `None`: the teammate's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskOverride {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Locks a standard mutex, recovering cleanly if a previous holder panicked.
pub(crate) fn lock_unpoisoned<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Locks by human card id. A plain mutex around the table, so a guard can clean up on drop.
#[derive(Default)]
pub(crate) struct CardLocks(std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>);

/// Holds a card's lock ([`Orchestrator::lock_card`]).
pub(crate) struct CardGuard<'a> {
    locks: &'a CardLocks,
    id: String,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Drop for CardGuard<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut locks = lock_unpoisoned(&self.locks.0);
        // Only the table holds it: nobody waits for this card. Waiters clone it under this
        // same table lock, so none can appear meanwhile.
        if locks
            .get(&self.id)
            .is_some_and(|l| Arc::strong_count(l) == 1)
        {
            locks.remove(&self.id);
        }
    }
}

pub struct Orchestrator {
    pub(crate) weak_self: Weak<Self>,
    pub(crate) store: Arc<dyn Store>,
    pub(crate) bus: Arc<EventBus>,
    pub(crate) host: Arc<dyn AgentHost>,
    pub(crate) workspaces: Arc<dyn WorkspaceProvider>,
    pub(crate) verifier: Arc<dyn Verifier>,
    pub(crate) config: OrchestratorConfig,
    locks: Mutex<HashMap<RunId, Arc<Mutex<()>>>>,
    /// Cards being answered or dismissed, by id ([`Self::lock_card`]).
    cards: CardLocks,
    /// Scheduled run_next requests, keyed by the work and the terminal source run.
    pub(crate) scheduled_rounds:
        std::sync::Mutex<std::collections::HashSet<(crossagents_core::WorkId, RunId)>>,
    pub(crate) round_wait_limit: std::sync::Mutex<std::time::Duration>,
    pub(crate) cancel_timeout: std::sync::Mutex<std::time::Duration>,
    relay_tasks: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    pub(crate) messaging: Mutex<crate::messaging::MessagingState>,
    /// Approvals waiting for the person, by question id.
    pub(crate) approvals: std::sync::Mutex<
        HashMap<
            String,
            tokio::sync::oneshot::Sender<crossagents_core::tool_lifecycle::ApprovalResolution>,
        >,
    >,
    /// Context tokens each agent last reported in use, for handoff cards.
    pub(crate) contexts: std::sync::Mutex<HashMap<AgentId, u64>>,
    /// Leads copied for a run, to be archived once the turn that closed it ends; their
    /// checkout goes when they are (`lead_left`).
    pub(crate) leaving: std::sync::Mutex<std::collections::HashSet<AgentId>>,
    /// Landed runs whose checkout goes once their lead's turn ends (`cleanup_after_land`),
    /// by lead: a lead that lands with `run_land` is mid-turn in that very checkout.
    pub(crate) land_cleanup: std::sync::Mutex<HashMap<AgentId, RunId>>,
    /// Commands agents are running now (`crate::running`).
    pub(crate) running: std::sync::Mutex<crate::running::RunningCommands>,
    /// Stages whose batch has ended and whose wakeup the lead already got, by run
    /// (`crate::stage`). In memory: after a restart a stage
    /// that ended meanwhile is reported once more, never lost.
    pub(crate) stage_wakeups: std::sync::Mutex<HashMap<RunId, std::collections::HashSet<u32>>>,
    /// How often one task's work has gone back to the same step or teammate, by (task, where
    /// it went) (`crate::handoff`): a bounce that would go
    /// on for ever stops at [`crate::handoff::MAX_BOUNCES`]. In memory, like stage wakes.
    pub(crate) bounces: std::sync::Mutex<HashMap<(TaskId, String), u32>>,
    /// What an agent's current turn failed with, until the turn ends: the stalled notice
    /// says why, or its issuer only nudges it into the same failure.
    pub(crate) turn_errors: std::sync::Mutex<HashMap<AgentId, String>>,
    /// Reviews whose reviewer was already reminded to give its verdict with the tools: the
    /// task, the reviewer and the review attempt. Their next empty turn goes to the lead.
    pub(crate) review_reminders:
        std::sync::Mutex<std::collections::HashSet<(TaskId, AgentId, u32)>>,
    /// The built-in browser's waiting requests. The GUI's live event
    /// streams are counted here, so a tool call knows at once whether a window is open.
    pub(crate) browser: crate::browser::Browser,
}

/// What a run says about a lead copied for it.
pub(crate) const COPIED_LEAD_NOTE: &str = "主导是复制出来的，没带上原会话的上下文";

pub(crate) fn short(id: impl ToString) -> String {
    let s = id.to_string().replace('-', "");
    s[s.len().saturating_sub(8)..].to_owned()
}

impl Orchestrator {
    /// An orchestrator over git workspaces, with checks run by the shell in the layout
    /// `config` names.
    pub fn new(
        store: Arc<dyn Store>,
        bus: Arc<EventBus>,
        host: Arc<dyn AgentHost>,
        config: OrchestratorConfig,
    ) -> Arc<Self> {
        let verifier = ShellVerifier {
            worktrees: Some(config.worktrees.clone()),
            locks: Some(config.locks.clone()),
            tool_dirs: config.tool_dirs.clone(),
            ..ShellVerifier::default()
        };
        Self::new_with_providers(
            store,
            bus,
            host,
            Arc::new(GitWorkspaces),
            Arc::new(verifier),
            config,
        )
    }

    pub(crate) fn new_with_providers(
        store: Arc<dyn Store>,
        bus: Arc<EventBus>,
        host: Arc<dyn AgentHost>,
        workspaces: Arc<dyn WorkspaceProvider>,
        verifier: Arc<dyn Verifier>,
        config: OrchestratorConfig,
    ) -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            weak_self: weak.clone(),
            store,
            bus,
            host,
            workspaces,
            verifier,
            config,
            locks: Mutex::default(),
            cards: CardLocks::default(),
            scheduled_rounds: std::sync::Mutex::default(),
            round_wait_limit: std::sync::Mutex::new(std::time::Duration::from_secs(120)),
            cancel_timeout: std::sync::Mutex::new(if cfg!(test) {
                std::time::Duration::from_secs(5)
            } else {
                std::time::Duration::from_secs(10)
            }),
            relay_tasks: std::sync::Mutex::new(Vec::new()),
            messaging: Mutex::default(),
            approvals: std::sync::Mutex::default(),
            contexts: std::sync::Mutex::default(),
            leaving: std::sync::Mutex::default(),
            land_cleanup: std::sync::Mutex::default(),
            running: std::sync::Mutex::default(),
            stage_wakeups: std::sync::Mutex::default(),
            bounces: std::sync::Mutex::default(),
            turn_errors: std::sync::Mutex::default(),
            review_reminders: std::sync::Mutex::default(),
            browser: crate::browser::Browser::default(),
        })
    }

    pub(crate) fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    /// The browser's live viewers: the hub's event route counts each stream here, so the
    /// browser tools can answer at once that a window is needed.
    pub fn viewers(&self) -> &Arc<crossagents_core::Viewers> {
        self.browser.viewers()
    }

    /// The first claim of a browser request wins; the next is a conflict (`crate::browser`).
    pub fn browser_claim(&self, id: &str, by: Option<String>) -> Result<(), CoreError> {
        self.browser.claim(id, by)
    }

    /// The GUI's answer to a browser request.
    pub fn browser_answer(
        &self,
        id: &str,
        answer: crate::browser::Answer,
    ) -> Result<(), CoreError> {
        self.browser.answer(id, answer)
    }

    /// A `browser_*` tool call: records it for the GUI and waits for the answer.
    pub(crate) async fn browser_tool(
        &self,
        caller: &Agent,
        tool: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        self.browser.request(&self.bus, caller, tool, input).await
    }

    pub(crate) async fn lock(&self, run: RunId) -> OwnedMutexGuard<()> {
        let lock = self.locks.lock().await.entry(run).or_default().clone();
        lock.lock_owned().await
    }

    /// Acquires the run's lock without waiting if it is currently free.
    pub(crate) async fn try_lock(&self, run: RunId) -> Option<OwnedMutexGuard<()>> {
        let lock = self.locks.lock().await.entry(run).or_default().clone();
        lock.try_lock_owned().ok()
    }

    /// The run's lock, for a change made outside the orchestrator that reads the run record
    /// and writes it back (the person's policy change). Every continuation pass holds it around
    /// its own read-modify-write; a rewrite outside it was undone a few milliseconds later by a
    /// pass that had read the run just before and wrote that copy back.
    pub async fn lock_run(&self, run: RunId) -> OwnedMutexGuard<()> {
        self.lock(run).await
    }

    #[cfg(test)]
    pub(crate) async fn has_lock(&self, run: RunId) -> bool {
        self.locks.lock().await.contains_key(&run)
    }

    /// One answer or dismissal of card `id` at a time: deciding a Work card starts a run,
    /// which takes seconds, and two decisions must not both act. The entry goes when the
    /// last holder or waiter lets go.
    pub(crate) fn round_wait_limit(&self) -> std::time::Duration {
        *lock_unpoisoned(&self.round_wait_limit)
    }

    pub(crate) async fn lock_card(&self, id: &str) -> CardGuard<'_> {
        let lock = lock_unpoisoned(&self.cards.0)
            .entry(id.to_owned())
            .or_default()
            .clone();
        CardGuard {
            locks: &self.cards,
            id: id.to_owned(),
            guard: Some(lock.lock_owned().await),
        }
    }

    /// Where a task's work goes: the branch it starts from and is compared with, and the
    /// working copy it merges into — its parent task's, else the run's.
    pub(crate) async fn base_of(
        &self,
        run: &Run,
        task: &Task,
    ) -> Result<(String, PathBuf), CoreError> {
        if !run.versioned() {
            return Ok((String::new(), run.repo.clone()));
        }
        if let Some(parent) = task.parent {
            let parent = self.store.get_task(parent).await?;
            if let (Some(branch), Some(dir)) = (parent.branch, parent.worktree) {
                return Ok((branch, dir));
            }
            return Err(CoreError::Conflict(format!(
                "the parent task #{} has no worktree any more",
                parent.key
            )));
        }
        // A lead in place gathers results in the hub's integration worktree, never in the
        // person's own directory.
        if run.leads_in_place() {
            let Some((branch, dir)) = self.inplace_base(run).await? else {
                return Err(CoreError::Conflict(format!(
                    "run {} has no integration workspace yet: no worker was dispatched, or it \
                     was removed",
                    run.id
                )));
            };
            return Ok((branch, dir));
        }
        Ok((run.branch.clone(), self.integration_path(run)))
    }

    pub(crate) fn integration_path(&self, run: &Run) -> PathBuf {
        if run.leads_in_place() {
            // There is no checkout of the hub's: the directory the lead works in is the one
            // the run is about (the person's, or a directory outside version control).
            return run.repo.clone();
        }
        worktree_path(
            &self.config.worktrees,
            &self.integration_key(run),
            "integration",
        )
    }

    /// Continuation branch names retain the first checkout's key across hub restarts.
    /// The first round keeps the existing crossagents/<run> branch and directory layout.
    pub(crate) fn integration_key(&self, run: &Run) -> String {
        run.branch
            .strip_prefix("crossagents/")
            .and_then(|name| name.split_once("-round-"))
            .map(|(key, _)| key.to_owned())
            .unwrap_or_else(|| short(run.id))
    }

    /// Walk only this group's branch chain. The last base is the actual landing target.
    pub(crate) async fn round_base(&self, run: &Run) -> Result<(String, Vec<Run>), CoreError> {
        if run.leads_in_place() {
            return Ok((run.base_branch.clone(), Vec::new()));
        }
        let rounds = self.store.list_runs().await?;
        let mut base = run.base_branch.clone();
        let mut parents = Vec::new();
        while let Some(parent) = rounds.iter().find(|r| {
            run.work_id.is_some() && r.work_id == run.work_id && r.branch == base && r.id != run.id
        }) {
            if parents.iter().any(|r: &Run| r.id == parent.id) {
                return Err(CoreError::Conflict("cyclic round branches".into()));
            }
            base = parent.base_branch.clone();
            parents.push(parent.clone());
        }
        Ok((base, parents))
    }

    /// Where `run`'s tasks work: git worktrees, or the directory itself. By what the
    /// workspace is, not where the lead works: a lead in place in a repository still needs
    /// git to read the content its checks ran on.
    pub(crate) fn ws_for(&self, run: &Run) -> &dyn WorkspaceProvider {
        if run.versioned() {
            self.workspaces.as_ref()
        } else {
            &InPlaceWorkspaces
        }
    }

    pub(crate) async fn publish(&self, kind: EventKind) {
        if let Err(err) = self.bus.publish(kind).await {
            tracing::error!(error = %err, "cannot publish event");
        }
    }

    /// Relays what `from` wrote to `to`, in the background; returns the message id.
    pub(crate) fn relay(
        &self,
        to: AgentId,
        from: AgentId,
        text: String,
        reply_to: Option<crossagents_core::MessageId>,
    ) -> crossagents_core::MessageId {
        let envelope = Envelope {
            reply_to,
            ..Envelope::new(MessageSource::Agent { agent_id: from }, text)
        };
        let id = envelope.id;
        self.send_in_background(to, envelope);
        id
    }

    /// The message [`Self::relay`] would send, built but not sent: a caller that keeps a
    /// record of it (a run's turn, `crate::attempts`) has its id before it goes.
    pub(crate) fn relay_envelope(&self, from: AgentId, text: String) -> Envelope {
        Envelope::new(MessageSource::Agent { agent_id: from }, text)
    }

    /// Sends an envelope built by [`Self::relay_envelope`], in the background: starting an
    /// agent can take minutes.
    pub(crate) fn send_in_background(&self, to: AgentId, envelope: Envelope) {
        let host = self.host.clone();
        let store = self.store.clone();
        let workspaces = self.workspaces.clone();
        let workspace_root = self.config.worktrees.clone();
        let handle = tokio::spawn(async move {
            // A teammate on a task is put back in the task's session before the message
            // reaches it. A review cannot run in another checkout.
            if let Err(err) = crate::claims::rejoin_segment(
                store.as_ref(), host.as_ref(), workspaces.as_ref(), &workspace_root, to,
            ).await {
                tracing::warn!(agent = %to, error = %err, "cannot deliver to the task's checkout");
                return;
            }
            if let Err(err) = host.send_envelope(to, envelope, false).await {
                tracing::warn!(agent = %to, error = %err, "cannot deliver message");
            }
        });
        if cfg!(test) {
            lock_unpoisoned(&self.relay_tasks).push(handle);
        }
    }

    /// Keeps a background send started elsewhere for `drain_relays` (tests only).
    pub(crate) fn track_relay(&self, handle: tokio::task::JoinHandle<()>) {
        if cfg!(test) {
            lock_unpoisoned(&self.relay_tasks).push(handle);
        }
    }

    /// Sends in the background: starting an agent can take minutes.
    pub(crate) fn deliver(&self, agent: AgentId, from: MessageSource, text: String) {
        let host = self.host.clone();
        tokio::spawn(async move {
            if let Err(err) = host.send(agent, from, text).await {
                tracing::warn!(%agent, error = %err, "cannot deliver message");
            }
        });
    }

    pub(crate) async fn set_run_status(
        &self,
        run: &mut Run,
        to: RunStatus,
        note: Option<String>,
    ) -> Result<(), CoreError> {
        let from = run.status;
        // A terminal transition always releases a deliberate discussion wait, even
        // when the run has no automatic continuation policy.
        if to.is_terminal() && run.is_waiting_for_user()
            && let Some(state) = run.continuation.as_deref_mut()
        {
            state.phase = "ended".into();
            state.next_step = "Run ended; no further wakeups.".into();
            state.next_at = None;
        }
        if from != to {
            // Only actual lifecycle transitions establish a pending clock. Metadata writes
            // and repeated status observations keep the first timestamp, including unknown.
            let waits_for_plan = to == RunStatus::AwaitingApproval && !run.config.auto_approves();
            let waits_for_landing = matches!(to, RunStatus::Completed | RunStatus::Failed)
                && run.delivery.as_ref().is_some_and(|delivery| delivery.awaits_landing());
            run.pending_since = (waits_for_plan || waits_for_landing).then(Utc::now);
        }
        run.status = to;
        if note.is_some() {
            run.note = note.clone();
        }
        run.updated_at = Utc::now();
        self.store.update_run(run).await?;
        // What wound up did stays in its workspace's history, where deleting the run cannot
        // take it (history.rs).
        if to.is_terminal() {
            self.record_history(run).await;
        }
        if from != to {
            self.publish(EventKind::RunStatusChanged {
                id: run.id,
                from,
                to,
                note,
            })
            .await;
        }
        Ok(())
    }

    pub(crate) async fn transition(
        &self,
        task: &mut Task,
        to: TaskStatus,
    ) -> Result<(), CoreError> {
        let from = task.status;
        task.status = from.transition(to)?;
        task.updated_at = Utc::now();
        self.store.update_task(task).await?;
        self.publish(EventKind::TaskStatusChanged {
            run_id: task.run_id,
            id: task.id,
            key: task.key.clone(),
            from,
            to,
            assignee: task.assignee,
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
impl Orchestrator {
    /// Tests await every relay started before their producer's completion barrier.
    pub(crate) async fn drain_relays(&self) {
        let tasks = std::mem::take(&mut *lock_unpoisoned(&self.relay_tasks));
        for task in tasks {
            task.await.expect("relay task panicked");
        }
    }
}
