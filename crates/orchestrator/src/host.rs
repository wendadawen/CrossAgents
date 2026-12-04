//! What the orchestrator needs from whoever runs the agents (the hub).

use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crossagents_core::{
    AccountCandidate, Agent, AgentId, CoreError, Envelope, MessageId, MessageSource, NoticeClass,
    PendingNotice, Run, RunId, RunStatus, SegmentPlan, SegmentSession, Store,
};
use serde_json::Value;

/// Where a task's worker runs, by quota.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Route {
    /// As planned: the teammate, on its own account.
    #[default]
    Same,
    /// The teammate on another account of the same vendor (for a segment in a new session).
    Account { account: String, reason: String },
    /// Another teammate (another vendor, or an account of its own) instead of the planned one.
    Teammate { agent: AgentId, reason: String },
    /// Nothing better is left; it runs as planned. Why, to say so.
    Exhausted { reason: String },
}

/// What a worker is, for the quota it may use before handing over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    /// A new segment, in a new CLI session: an account at 90% of its window already hands
    /// over, so a fresh session never starts on one about to run out.
    Fresh,
    /// A task in rework: its worker keeps the account until 98%, because the vendor's
    /// prompt cache for the earlier attempt lives there and a switch would pay for the
    /// whole conversation again.
    Rework,
}

/// What routing decided for one dispatch, and how it got there.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RouteDecision {
    pub route: Route,
    /// The account the worker runs on, when routing knows it.
    pub chosen: Option<String>,
    /// The same vendor's accounts weighed, best first, each with why it ranks there.
    pub candidates: Vec<AccountCandidate>,
    /// Whether the teammate's own account can still take the work in this mode (a false
    /// here with a move below is why a teammate cannot take a task in its own conversation).
    pub current_usable: bool,
    /// Accounts whose unused quota resets away soon: worth more work now (§2.5).
    pub expiring: Vec<ExpiringQuota>,
}

/// An account window that will be replaced soon with much of it unused.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpiringQuota {
    pub account: String,
    pub provider: String,
    pub window: String,
    /// Percent of the window still unused.
    pub remaining_percent: f64,
    pub resets_at: DateTime<Utc>,
}

impl ExpiringQuota {
    /// One line for the run's lead: dispatch more work while the quota lasts.
    pub fn line(&self) -> String {
        let minutes = (self.resets_at - Utc::now()).num_minutes().max(0);
        format!(
            "{} account {} has {:.0}% of its {} window left and it resets in {}h{}m: dispatch more work there while it lasts.",
            self.provider,
            self.account,
            self.remaining_percent,
            self.window,
            minutes / 60,
            minutes % 60
        )
    }
}

/// Identity of one durably reserved continuation wake. Delivery may move the notice
/// between carriers, but only the run's current decision can authorize that version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinuationIntent {
    pub run: RunId,
    pub owner: AgentId,
    pub version: DateTime<Utc>,
}

impl ContinuationIntent {
    pub fn topic(self) -> String {
        format!("continuation:{}", self.run)
    }

    pub fn from_notice(notice: &PendingNotice) -> Option<Self> {
        Some(Self {
            run: notice.topic.strip_prefix("continuation:")?.parse().ok()?,
            owner: notice.agent,
            version: notice.updated_at,
        })
    }

    pub fn is_valid_for(self, run: &Run) -> bool {
        run.id == self.run
            && run.planner == self.owner
            && matches!(run.status, RunStatus::Planning | RunStatus::Running)
            && run.config.policy.continuation.is_some()
            && run.continuation.as_deref().is_some_and(|state| {
                state.owner == self.owner
                    && !state.is_waiting_for_user()
                    && !state.health.is_paused()
                    && state.last_attempt_at == Some(self.version)
            })
    }
}

/// A continuation decision prepared by the orchestrator, already under its run lock.
/// The host can order its durable write against inbox admission without owning policy.
pub struct ContinuationDecision<'a> {
    store: &'a dyn Store,
    run: &'a Run,
}

impl<'a> ContinuationDecision<'a> {
    pub(crate) fn new(store: &'a dyn Store, run: &'a Run) -> Self {
        Self { store, run }
    }

    pub fn run_id(&self) -> RunId {
        self.run.id
    }

    pub fn owner(&self) -> AgentId {
        self.run.planner
    }

    pub async fn commit(self) -> Result<(), CoreError> {
        self.store.update_run(self.run).await
    }
}

#[async_trait]
pub trait AgentHost: Send + Sync {
    /// Delivers a message to an agent, starting it if needed.
    async fn send(
        &self,
        agent: AgentId,
        from: MessageSource,
        text: String,
    ) -> Result<(), CoreError>;
    /// Delivers a prepared message (id fixed by the sender, possibly a reply); `now` puts it
    /// first and interrupts the running turn.
    async fn send_envelope(
        &self,
        agent: AgentId,
        envelope: Envelope,
        now: bool,
    ) -> Result<(), CoreError>;
    /// Stops the agent's running turn, if any.
    async fn interrupt(&self, agent: AgentId) -> Result<(), CoreError>;
    /// Takes back a message that has not started yet.
    async fn withdraw(&self, agent: AgentId, message: MessageId) -> Result<(), CoreError>;
    /// Records a notice for the agent. `class` decides whether it wakes them now
    /// (see `Runtime::notify`).
    async fn notify(
        &self,
        agent: AgentId,
        topic: &str,
        line: &str,
        class: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError>;
    /// Records a reserved continuation wake using its durable version as notice identity.
    async fn notify_continuation(
        &self,
        intent: ContinuationIntent,
        line: &str,
    ) -> Result<(), CoreError> {
        self.notify(intent.owner, &intent.topic(), line, NoticeClass::Decide)
            .await
    }
    /// Persists an explicit continuation decision. Hosts that own a live inbox serialize
    /// this write with claiming a wake, and reconcile their pending carriers afterwards.
    async fn commit_continuation(
        &self,
        decision: ContinuationDecision<'_>,
    ) -> Result<(), CoreError> {
        decision.commit().await
    }
    /// Where the work of `template` should run, given what the accounts have left
    /// and what it is (`mode`). `team` are the run's teammates to
    /// fall back on; `limited` is an agent whose account just hit its limit. The decision
    /// also carries the accounts weighed and why, for the run's trace.
    async fn route(
        &self,
        template: AgentId,
        team: &[AgentId],
        limited: Option<AgentId>,
        mode: RouteMode,
    ) -> RouteDecision {
        let _ = (template, team, limited, mode);
        RouteDecision::default()
    }
    /// Registers a new agent (`agent_spawn`); fails if its plugin is unknown. An empty name
    /// gets a made-up one, a taken one an ordinal ("Nova 2").
    async fn spawn_agent(&self, agent: Agent) -> Result<Agent, CoreError>;
    /// The models an account that is logged in can run for `plugin` (empty: no such account).
    async fn available_models(&self, plugin: &str) -> Result<Vec<String>, CoreError>;
    /// The plugins agents can run on.
    fn plugin_names(&self) -> Vec<String> {
        Vec::new()
    }
    /// Words no agent name may contain: vendors' and every known model's.
    fn denied_name_words(&self) -> Vec<String>;
    /// Changes an agent's model, from its next turn when it is running.
    async fn set_model(&self, agent: AgentId, model: Option<String>) -> Result<Agent, CoreError>;
    /// Spend of a run (or of everything) and the accounts' quota, for `usage_get`.
    async fn usage_report(&self, run: Option<RunId>) -> Result<Value, CoreError>;
    /// Archives an agent (and its team, when it leads a work group): stopped and out of the
    /// lists, its transcript kept. Nothing the orchestrator does deletes an agent; only a
    /// person does.
    async fn archive_agent(&self, agent: AgentId) -> Result<(), CoreError>;
    /// Archives the agent as [`AgentHost::archive_agent`] does, but only once its turn has
    /// ended and nothing waits for it (now when it is idle): a lead closing its own run is
    /// still in the turn that called `run_finish`, and stopping it there cuts off its reply
    /// to the person. `true` when it was archived now.
    async fn archive_agent_after_turn(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.archive_agent(agent).await.map(|_| true)
    }
    /// Stops the agent's session and process, keeping the agent; its next message starts it
    /// again.
    async fn stop_agent(&self, agent: AgentId) -> Result<(), CoreError>;
    /// Moves the agent to work in `dir`; [`CoreError::Busy`] while
    /// a turn runs or messages wait for it. With `carry` its session resumes there at once,
    /// and failing to is an error: it never quietly becomes a new session.
    async fn place(&self, agent: AgentId, dir: &Path, carry: bool) -> Result<(), CoreError> {
        let _ = (agent, dir, carry);
        Err(CoreError::Unsupported("moving agents".into()))
    }
    /// Moves the teammate into `dir` for a segment of its life, a task: in a new CLI session, in the conversation it has now, or in the task's
    /// own session rejoined by id, as `plan` says, and on the model, effort and account the
    /// plan names for this segment only. [`Self::send_home`] ends the segment: the teammate's
    /// own conversation, model and account come back. [`CoreError::Busy`] while a turn runs
    /// or messages wait for it. Failing to resume a session is an error, never a new one.
    /// The default moves the agent and leaves the rest to the host.
    async fn begin_segment(
        &self,
        agent: AgentId,
        dir: &Path,
        plan: &SegmentPlan,
    ) -> Result<(), CoreError> {
        self.place(agent, dir, plan.session != SegmentSession::New)
            .await
    }
    /// Sends the agent back to its workspace: now when it is idle, else once its turn ends.
    /// `true` when it moved now.
    async fn send_home(&self, agent: AgentId) -> Result<bool, CoreError> {
        let _ = agent;
        Err(CoreError::Unsupported("moving agents".into()))
    }
    /// Whether a turn runs or any message is queued. Unknown hosts fail closed.
    async fn is_busy(&self, agent: AgentId) -> bool {
        let _ = agent;
        true
    }
    /// Whether a message waits for the agent, asked just after its turn ended (a turn cut
    /// short by `agent_send` with `now: true` has one). Unknown hosts say no.
    async fn has_queued(&self, agent: AgentId) -> bool {
        let _ = agent;
        false
    }
    /// Whether a person waits on the agent: its turn answers their message, or one waits.
    async fn serving_person(&self, agent: AgentId) -> bool {
        let _ = agent;
        false
    }
    /// Brings an archived agent back to the lists (and its team with it).
    async fn restore_agent(&self, agent: AgentId) -> Result<(), CoreError> {
        let _ = agent;
        Err(CoreError::Unsupported("restoring agents".into()))
    }
    /// Whether the agent's driver resumes its session in another directory (`move_cwd`).
    async fn can_move(&self, agent: &Agent) -> bool {
        let _ = agent;
        false
    }
    /// Ends the agent's session so that its next message opens a new one, the way a new round
    /// starts (the lead keeps its id, name and conversation in the transcript). Busy only while
    /// a turn runs: messages waiting for the agent move to the new session. `Ok(false)` when the
    /// host keeps the session (an agent that runs outside it).
    async fn renew_session(&self, agent: AgentId) -> Result<bool, CoreError> {
        let _ = agent;
        Ok(false)
    }
}
