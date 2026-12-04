//! What each task spent: the task ledger.
//!
//! The ledger is replayed from the event log, as [`crate::workspace::usage`] is,
//! so a restart loses nothing. Every `agent.usage` report is put down to the task its agent was
//! last given work on (a worker by `task.status_changed`, a reviewer by `task.reviewer`), so a
//! task's spend keeps adding up across hand-overs, session restarts and rework: nothing resets
//! when a new agent picks the task up.
//!
//! Agents report cumulative figures per session. A session that starts again (`starting`)
//! counts from zero, as in [`crate::workspace::usage`]. Dollars are the agents' own reports (`cost_usd`)
//! and the price table's estimate; the two are kept apart, and neither is a hard cap.
//!
//! "Idle" counts from the last sign of progress on a task. An agent's own activity counts as
//! progress too, so a long turn that keeps calling tools or writing output is not idle: the
//! assignee's activity while the task is being worked on, and the reviewer's while it is under
//! review. The usage of a turn only arrives when the turn ends, so it cannot serve as the signal.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use crossagents_core::{
    AgentId, AgentStatus, Event, EventKind, RunId, TaskId, TaskStatus, TokenUsage,
};

use crate::workspace::usage::{Price, Prices};

/// What an agent is doing right now, for attribution.
#[derive(Default)]
struct AgentState {
    model: Option<String>,
    /// The task the agent was last given work on, or reviewed.
    task: Option<TaskId>,
    /// The current session's cumulative token counts and cost.
    tokens: TokenUsage,
    session_cost: f64,
    session_requests: Option<u64>,
}

/// Everything one task has spent so far.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct TaskSpend {
    pub run: Option<RunId>,
    pub key: String,
    pub status: Option<TaskStatus>,
    /// Input that missed the prompt cache (cache writes not included).
    pub input: u64,
    pub cached_input: u64,
    pub cache_write_input: u64,
    pub output: u64,
    /// Total tokens as the agents report them (`tokens.total`).
    pub tokens: u64,
    /// Dollars the agents reported, summed over sessions.
    pub reported_usd: f64,
    /// Whether any agent reported a cost.
    pub cost_reported: bool,
    /// Dollars by the price table. Only meaningful while `unpriced` is empty.
    pub estimated_usd: f64,
    /// Models that spent without a price-table row.
    pub unpriced: BTreeSet<String>,
    /// Model requests, summed over the sessions that report them.
    pub requests: u64,
    /// Whether any session reported request counts.
    pub requests_seen: bool,
    /// Whether a session with usage reported no request count (the sum is then a lower bound).
    pub requests_missing: bool,
    /// Whether any usage was reported for the task.
    pub saw_usage: bool,
    /// Every agent that worked on or reviewed the task.
    pub agents: BTreeSet<AgentId>,
    /// Acceptance checks and commands run in the task's worktree, in milliseconds.
    pub check_ms: u64,
    pub started: Option<DateTime<Utc>>,
    pub ended: Option<DateTime<Utc>>,
    /// The last time anything moved on the task.
    #[cfg_attr(not(test), allow(dead_code))]
    pub last_progress: Option<DateTime<Utc>>,
}

/// Who holds a task right now, as the events last said.
#[derive(Default)]
struct Hands {
    assignee: Option<AgentId>,
    reviewer: Option<AgentId>,
}

/// The per-task ledger, replayed from events.
#[derive(Default)]
pub(crate) struct TaskLedger {
    prices: Prices,
    agents: HashMap<AgentId, AgentState>,
    tasks: BTreeMap<TaskId, TaskSpend>,
    /// The current assignee and reviewer of each task.
    hands: HashMap<TaskId, Hands>,
    /// The tasks each agent is the current assignee or reviewer of, to find whose activity
    /// counts for a task. Kept in step with `hands`.
    on_task: HashMap<AgentId, BTreeSet<TaskId>>,
}

impl TaskLedger {
    /// An empty ledger that prices tokens with `prices` (the hub's price table).
    pub(crate) fn new(prices: Prices) -> Self {
        Self {
            prices,
            ..Self::default()
        }
    }

    fn task(&mut self, id: TaskId) -> &mut TaskSpend {
        self.tasks.entry(id).or_default()
    }

    /// Makes `agent` the task's assignee (`None`: nobody holds it now).
    fn set_assignee(&mut self, task: TaskId, agent: Option<AgentId>) {
        let old = std::mem::replace(&mut self.hands.entry(task).or_default().assignee, agent);
        if old == agent {
            return;
        }
        if let Some(old) = old {
            self.unlink(old, task);
        }
        if let Some(agent) = agent {
            self.on_task.entry(agent).or_default().insert(task);
        }
    }

    /// Makes `agent` the task's reviewer for the review it is in.
    fn set_reviewer(&mut self, task: TaskId, agent: AgentId) {
        let old = self.hands.entry(task).or_default().reviewer.replace(agent);
        if old == Some(agent) {
            return;
        }
        if let Some(old) = old {
            self.unlink(old, task);
        }
        self.on_task.entry(agent).or_default().insert(task);
    }

    /// Takes `task` off `agent`'s list, unless the agent still holds a hand on it.
    fn unlink(&mut self, agent: AgentId, task: TaskId) {
        let held = self
            .hands
            .get(&task)
            .is_some_and(|h| h.assignee == Some(agent) || h.reviewer == Some(agent));
        if held {
            return;
        }
        if let Some(tasks) = self.on_task.get_mut(&agent) {
            tasks.remove(&task);
            let empty = tasks.is_empty();
            if empty {
                self.on_task.remove(&agent);
            }
        }
    }

    /// An agent's turn, output or tool call: its clock-only sign of life. It moves the last
    /// progress of each task it is working on now (assignee while the task is being worked on,
    /// reviewer while it is under review). This runs for every output chunk, so it does nothing
    /// but that.
    fn activity(&mut self, agent: AgentId, at: DateTime<Utc>) {
        let Some(tasks) = self.on_task.get(&agent) else {
            return;
        };
        for task in tasks {
            let (Some(hands), Some(spend)) = (self.hands.get(task), self.tasks.get_mut(task))
            else {
                continue;
            };
            let working = match spend.status {
                Some(TaskStatus::Running | TaskStatus::Retrying | TaskStatus::Verifying) => {
                    hands.assignee == Some(agent)
                }
                Some(TaskStatus::Reviewing) => hands.reviewer == Some(agent),
                _ => false,
            };
            if working {
                spend.last_progress = Some(at);
            }
        }
    }

    pub(crate) fn apply(&mut self, event: &Event) {
        let at = event.ts;
        match &event.kind {
            EventKind::AgentCreated { agent } => {
                let state = self.agents.entry(agent.id).or_default();
                state.model.clone_from(&agent.model);
            }
            EventKind::AgentUpdated { agent } => {
                self.agents
                    .entry(agent.id)
                    .or_default()
                    .model
                    .clone_from(&agent.model);
            }
            EventKind::AgentModelChanged { id, model, .. } => {
                self.agents.entry(*id).or_default().model.clone_from(model);
            }
            EventKind::AgentStatusChanged {
                id,
                to: AgentStatus::Starting,
                ..
            } => {
                let state = self.agents.entry(*id).or_default();
                state.tokens = TokenUsage::default();
                state.session_cost = 0.0;
                state.session_requests = None;
            }
            EventKind::TaskStatusChanged {
                run_id,
                id,
                key,
                to,
                assignee,
                ..
            } => {
                let task = self.task(*id);
                task.run = Some(*run_id);
                task.key.clone_from(key);
                task.status = Some(*to);
                task.last_progress = Some(at);
                if *to == TaskStatus::Running && task.started.is_none() {
                    task.started = Some(at);
                }
                if to.is_terminal() {
                    task.ended = Some(at);
                }
                if let Some(agent) = assignee {
                    task.agents.insert(*agent);
                    self.agents.entry(*agent).or_default().task = Some(*id);
                }
                self.set_assignee(*id, *assignee);
            }
            EventKind::TaskReviewer {
                run_id,
                id,
                key,
                reviewer,
            } => {
                let task = self.task(*id);
                task.run = Some(*run_id);
                task.key.clone_from(key);
                task.agents.insert(*reviewer);
                task.last_progress = Some(at);
                self.agents.entry(*reviewer).or_default().task = Some(*id);
                self.set_reviewer(*id, *reviewer);
            }
            EventKind::AgentTurnStarted { id, .. }
            | EventKind::AgentOutput { id, .. }
            | EventKind::AgentToolObserved { id, .. }
            | EventKind::AgentToolCall { id, .. }
            | EventKind::AgentToolCallUpdated { id, .. }
            | EventKind::AgentToolOutput { id, .. }
            | EventKind::AgentToolDetail { id, .. }
            | EventKind::AgentToolUsed { id, .. } => self.activity(*id, at),
            EventKind::AgentMcpRequest { key, .. } => self.activity(key.agent_id, at),
            EventKind::AgentMcpExecution { key, .. } => self.activity(key.request.agent_id, at),
            EventKind::TaskProgress { id, .. } => {
                self.task(*id).last_progress = Some(at);
            }
            EventKind::TaskChecked { id, .. } => {
                self.task(*id).last_progress = Some(at);
            }
            EventKind::TaskCheckTimed {
                run_id,
                id,
                key,
                duration_ms,
            } => {
                let task = self.task(*id);
                task.run = Some(*run_id);
                task.key.clone_from(key);
                task.check_ms += duration_ms;
                task.last_progress = Some(at);
            }
            EventKind::TaskCommand {
                id, duration_ms, ..
            } => {
                let task = self.task(*id);
                task.check_ms += duration_ms;
                task.last_progress = Some(at);
            }
            EventKind::AgentUsage {
                id,
                cost_usd,
                tokens,
                ..
            } => self.usage(*id, *cost_usd, tokens.as_ref(), at),
            _ => {}
        }
    }

    fn usage(
        &mut self,
        agent: AgentId,
        cost: Option<f64>,
        tokens: Option<&TokenUsage>,
        at: DateTime<Utc>,
    ) {
        let Some(state) = self.agents.get_mut(&agent) else {
            return;
        };
        let Some(task_id) = state.task else {
            return; // not on any task yet
        };
        let model = state.model.clone();
        let mut delta_cost = 0.0;
        let mut fresh = 0;
        let (mut cached, mut write, mut output, mut total) = (0, 0, 0, 0);
        let mut requests_delta = None;
        if let Some(counts) = tokens {
            let previous = std::mem::take(&mut state.tokens);
            let input = counts.input.saturating_sub(previous.input);
            cached = counts.cached_input.saturating_sub(previous.cached_input);
            write = counts
                .cache_write_input
                .saturating_sub(previous.cache_write_input);
            output = counts.output.saturating_sub(previous.output);
            total = counts.total.saturating_sub(previous.total);
            fresh = input.saturating_sub(cached).saturating_sub(write);
            requests_delta = match counts.requests {
                Some(now) => {
                    let before = state.session_requests.unwrap_or(0);
                    state.session_requests = Some(now);
                    Some(Some(now.saturating_sub(before)))
                }
                None => Some(None),
            };
            state.tokens = counts.clone();
        }
        if let Some(reported) = cost {
            delta_cost = (reported - state.session_cost).max(0.0);
            state.session_cost = reported;
        }
        let price: Option<&Price> = model.as_deref().and_then(|m| self.prices.get(m));
        let task = self.tasks.entry(task_id).or_default();
        task.last_progress = Some(at);
        if cost.is_some() {
            task.reported_usd += delta_cost;
            task.cost_reported = true;
        }
        if tokens.is_some() {
            task.saw_usage = true;
            task.input += fresh;
            task.cached_input += cached;
            task.cache_write_input += write;
            task.output += output;
            task.tokens += total;
            match requests_delta {
                Some(Some(delta)) => {
                    task.requests += delta;
                    task.requests_seen = true;
                }
                Some(None) => task.requests_missing = true,
                None => {}
            }
            match price {
                Some(price) => {
                    task.estimated_usd += (fresh as f64 * price.input
                        + cached as f64 * price.cached_input
                        + write as f64 * price.cache_write_input
                        + output as f64 * price.output)
                        / 1_000_000.0;
                }
                None if fresh + cached + write + output > 0 => {
                    task.unpriced
                        .insert(model.unwrap_or_else(|| "default".to_owned()));
                }
                None => {}
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn spend(&self, task: TaskId) -> Option<&TaskSpend> {
        self.tasks.get(&task)
    }

    /// Every task with any figures, by id.
    pub(crate) fn tasks(&self) -> impl Iterator<Item = (TaskId, &TaskSpend)> {
        self.tasks.iter().map(|(id, spend)| (*id, spend))
    }

    /// Minutes the task has been on, from its first start to its end, or to `now`.
    pub(crate) fn minutes(&self, task: TaskId, now: DateTime<Utc>) -> Option<f64> {
        let spend = self.tasks.get(&task)?;
        let started = spend.started?;
        let end = spend.ended.unwrap_or(now);
        Some((end - started).num_milliseconds().max(0) as f64 / 60_000.0)
    }

    /// Minutes since anything moved on a task that is being worked on, or `None` if it is not.
    #[cfg(test)]
    pub(crate) fn idle_minutes(&self, task: TaskId, now: DateTime<Utc>) -> Option<f64> {
        let spend = self.tasks.get(&task)?;
        let working = matches!(
            spend.status,
            Some(TaskStatus::Running)
                | Some(TaskStatus::Retrying)
                | Some(TaskStatus::Verifying)
                | Some(TaskStatus::Reviewing)
        );
        if !working {
            return None;
        }
        let last = spend.last_progress?;
        Some((now - last).num_milliseconds().max(0) as f64 / 60_000.0)
    }

    /// The whole run's tasks, replayed from the store's event log.
    #[cfg(test)]
    pub(crate) async fn replay(
        store: &dyn crossagents_core::Store,
        prices: Prices,
    ) -> Result<Self, crossagents_core::CoreError> {
        let mut ledger = Self::new(prices);
        let mut after = 0;
        loop {
            let page = store.events_since(after, 1000).await?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            for event in &page {
                ledger.apply(event);
            }
        }
        Ok(ledger)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};
    use crossagents_core::{
        Agent, AgentStatus, EVENT_SCHEMA_VERSION, MessageId, Store, TaskStatus, ToolStatus,
    };
    use crossagents_store_sqlite::SqliteStore;

    use super::*;

    fn ev(seq: u64, at: DateTime<Utc>, kind: EventKind) -> Event {
        Event {
            seq,
            id: uuid::Uuid::now_v7(),
            ts: at,
            schema: EVENT_SCHEMA_VERSION,
            kind,
        }
    }

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 9, 10, 0, 0).unwrap() + Duration::minutes(minute)
    }

    fn agent(model: &str) -> Agent {
        Agent {
            id: AgentId::new(),
            name_source: crossagents_core::NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: std::path::PathBuf::new(),
            name: "w".into(),
            plugin: "mock".into(),
            driver: None,
            model: Some(model.into()),
            cwd: ".".into(),
            config: serde_json::Value::Null,
            status: AgentStatus::Stopped,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn counts(total: u64, requests: Option<u64>) -> TokenUsage {
        TokenUsage {
            input: total / 2,
            cached_input: total / 4,
            cache_write_input: 10,
            output: total / 4,
            total,
            requests,
            ..TokenUsage::default()
        }
    }

    fn prices() -> Prices {
        let mut prices = Prices::new();
        prices.insert(
            "priced".into(),
            Price {
                input: 1_000_000.0,
                cached_input: 0.0,
                cache_write_input: 0.0,
                output: 0.0,
            },
        );
        prices
    }

    struct Log {
        seq: u64,
        events: Vec<Event>,
    }

    impl Log {
        fn new() -> Self {
            Self {
                seq: 0,
                events: Vec::new(),
            }
        }
        fn push(&mut self, minute: i64, kind: EventKind) {
            self.seq += 1;
            self.events.push(ev(self.seq, at(minute), kind));
        }
    }

    fn assign(run: RunId, task: TaskId, to: AgentId) -> EventKind {
        EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(to),
        }
    }

    fn usage(id: AgentId, cost: Option<f64>, tokens: Option<TokenUsage>) -> EventKind {
        EventKind::AgentUsage {
            id,
            used: 0,
            size: 0,
            cost_usd: cost,
            tokens,
        }
    }

    #[test]
    fn spend_follows_the_task_across_agents_and_sessions_without_resetting() {
        let (run, task) = (RunId::new(), TaskId::new());
        let (first, second) = (agent("priced"), agent("priced"));
        let mut log = Log::new();
        log.push(
            0,
            EventKind::AgentCreated {
                agent: first.clone(),
            },
        );
        log.push(
            0,
            EventKind::AgentCreated {
                agent: second.clone(),
            },
        );
        log.push(1, assign(run, task, first.id));
        log.push(
            2,
            EventKind::AgentStatusChanged {
                id: first.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            },
        );
        log.push(3, usage(first.id, Some(0.10), Some(counts(400, Some(2)))));
        log.push(4, usage(first.id, Some(0.25), Some(counts(1000, Some(5)))));
        // The first worker is replaced: the task's spend keeps adding up.
        log.push(5, assign(run, task, second.id));
        log.push(
            6,
            EventKind::AgentStatusChanged {
                id: second.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            },
        );
        log.push(7, usage(second.id, Some(0.05), Some(counts(200, Some(1)))));
        // The first worker's session restarts: its counts start from zero again.
        log.push(
            8,
            EventKind::AgentStatusChanged {
                id: first.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            },
        );
        log.push(9, usage(first.id, Some(0.03), Some(counts(100, None))));

        let ledger = {
            let mut ledger = TaskLedger::new(prices());
            for event in &log.events {
                ledger.apply(event);
            }
            ledger
        };
        let spend = ledger.spend(task).unwrap();
        // 1000 tokens from the first worker's first session, 200 from the second, 100 more after
        // the restart: nothing is lost or reset.
        assert_eq!(spend.tokens, 1000 + 200 + 100);
        assert!((spend.reported_usd - (0.25 + 0.05 + 0.03)).abs() < 1e-9);
        assert_eq!(spend.requests, 5 + 1, "the restarted session reported none");
        assert!(
            spend.requests_missing,
            "a session without counts makes the sum a lower bound"
        );
        assert_eq!(spend.agents.len(), 2);
        assert!(spend.unpriced.is_empty());
        assert!(spend.estimated_usd > 0.0, "priced tokens are estimated");
    }

    fn turn_started(id: AgentId) -> EventKind {
        EventKind::AgentTurnStarted {
            id,
            message_id: MessageId::new(),
        }
    }

    fn tool_call(id: AgentId) -> EventKind {
        EventKind::AgentToolCall {
            id,
            tool_call_id: "call".into(),
            title: "read file".into(),
            kind: None,
            status: ToolStatus::InProgress,
        }
    }

    fn status(run: RunId, task: TaskId, to: TaskStatus, assignee: Option<AgentId>) -> EventKind {
        EventKind::TaskStatusChanged {
            run_id: run,
            id: task,
            key: "a".into(),
            from: TaskStatus::Running,
            to,
            assignee,
        }
    }

    fn reviewer(run: RunId, task: TaskId, reviewer: AgentId) -> EventKind {
        EventKind::TaskReviewer {
            run_id: run,
            id: task,
            key: "a".into(),
            reviewer,
        }
    }

    #[tokio::test]
    async fn the_replayed_ledger_matches_the_live_one() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let (run, task) = (RunId::new(), TaskId::new());
        let (worker, judge) = (agent("priced"), agent("priced"));
        let kinds = [
            EventKind::AgentCreated {
                agent: worker.clone(),
            },
            EventKind::AgentCreated {
                agent: judge.clone(),
            },
            assign(run, task, worker.id),
            turn_started(worker.id),
            tool_call(worker.id),
            usage(worker.id, Some(0.1), Some(counts(300, Some(2)))),
            status(run, task, TaskStatus::Reviewing, Some(worker.id)),
            reviewer(run, task, judge.id),
            tool_call(judge.id),
        ];
        let mut live = TaskLedger::new(prices());
        for kind in kinds {
            let event = store.append_event(kind).await.unwrap();
            live.apply(&event);
        }
        let replayed = TaskLedger::replay(&store, prices()).await.unwrap();
        let now = Utc::now();
        assert_eq!(live.spend(task), replayed.spend(task));
        assert_eq!(
            live.idle_minutes(task, now),
            replayed.idle_minutes(task, now)
        );
        assert!(
            live.idle_minutes(task, now).is_some(),
            "the task is under review"
        );
    }

    #[test]
    fn a_finished_task_is_not_idle_and_its_minutes_stop_at_its_end() {
        let (run, task) = (RunId::new(), TaskId::new());
        let worker = agent("priced");
        let mut log = Log::new();
        log.push(
            0,
            EventKind::AgentCreated {
                agent: worker.clone(),
            },
        );
        log.push(1, assign(run, task, worker.id));
        log.push(
            6,
            EventKind::TaskStatusChanged {
                run_id: run,
                id: task,
                key: "a".into(),
                from: TaskStatus::Running,
                to: TaskStatus::Merged,
                assignee: Some(worker.id),
            },
        );
        let mut ledger = TaskLedger::new(prices());
        for event in &log.events {
            ledger.apply(event);
        }
        assert_eq!(ledger.idle_minutes(task, at(600)), None);
        assert_eq!(ledger.minutes(task, at(600)), Some(5.0));
    }
}
