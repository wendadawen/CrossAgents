//! Cost and context usage, computed from the event log.
//!
//! ACP reports a session's cumulative cost; the cost of a session is the last value it
//! reported, and a new session starts when the agent goes to `starting`.
//!
//! Token counts are a driver session's own, cumulative from zero: every driver reports them that
//! way. Codex's notifications carry its thread's whole history (a resumed thread has one), so its
//! driver rebases them to the session's first call (`codex_native::ThreadSink::emit`). The
//! session's tokens are the deltas between its readings here, which add up to its last reading.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use crossagents_api_types::{UsageGroup, UsageResponse, UsageRow};
use crossagents_core::{
    AgentId, AgentStatus, CoreError, EventKind, RunId, Store, TaskId, TokenUsage,
};
use std::path::Path;

use crate::workspace::task_cost::{TaskLedger, TaskSpend};

#[derive(Clone, serde::Deserialize)]
pub(crate) struct Price {
    pub input: f64,
    pub cached_input: f64,
    pub cache_write_input: f64,
    pub output: f64,
}
pub(crate) type Prices = HashMap<String, Price>;

/// The price table in the hub home (`prices.toml`), by model id; empty without one.
pub(crate) fn price_table(home: &Path) -> Prices {
    std::fs::read_to_string(home.join("prices.toml"))
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default()
}

const PAGE: u32 = 1000;

#[derive(Default)]
struct AgentUsage {
    name: String,
    model: Option<String>,
    run: Option<RunId>,
    sessions: u32,
    closed_cost: f64,
    session_cost: Option<f64>,
    reported: bool,
    peak_context: u64,
    tokens: TokenUsage,
    cache_write: u64,
    requests: Option<u64>,
    requests_known: bool,
    requests_lost: bool,
    session_requests: Option<u64>,
    estimate: f64,
    estimate_known: bool,
    saw_tokens: bool,
    session_has_tokens: bool,
    missing_session: bool,
}

impl AgentUsage {
    fn record_requests(&mut self, requests: Option<u64>) {
        match requests {
            Some(count) => {
                let delta = count.saturating_sub(self.session_requests.unwrap_or(0));
                self.requests = Some(self.requests.unwrap_or(0) + delta);
                self.session_requests = Some(count);
                self.requests_known = !self.requests_lost;
            }
            None if self.session_requests.is_some() => {
                self.requests_lost = true;
                self.requests_known = false;
            }
            None => {}
        }
    }

    fn close_session(&mut self, ended: bool) {
        self.closed_cost += self.session_cost.take().unwrap_or(0.0);
        if self.sessions > 0 && !self.session_has_tokens {
            self.missing_session = true;
        }
        if ended && self.sessions > 0 && self.session_has_tokens && self.session_requests.is_none()
        {
            self.requests_lost = true;
            self.requests_known = false;
        }
        self.session_has_tokens = false;
        self.session_requests = None;
        self.tokens = TokenUsage::default();
    }
}

fn fold_agent_event(
    agents: &mut HashMap<AgentId, AgentUsage>,
    prices: &Prices,
    kind: EventKind,
) {
    match kind {
        EventKind::AgentCreated { agent } => {
            let usage = agents.entry(agent.id).or_default();
            usage.name = agent.name;
            usage.model = agent.model;
        }
        EventKind::AgentUpdated { agent } => {
            let usage = agents.entry(agent.id).or_default();
            usage.name = agent.name;
            usage.model = agent.model;
        }
        EventKind::AgentStatusChanged {
            id,
            to: AgentStatus::Starting,
            ..
        } => {
            let usage = agents.entry(id).or_default();
            usage.close_session(true);
            usage.sessions += 1;
        }
        EventKind::AgentModelChanged { id, model, .. } => {
            agents.entry(id).or_default().model = model;
        }
        EventKind::AgentUsage {
            id,
            size: _,
            used,
            cost_usd,
            tokens,
            ..
        } => {
            let usage = agents.entry(id).or_default();
            usage.peak_context = usage.peak_context.max(used);
            if let Some(tokens) = tokens {
                let previous = &usage.tokens;
                let input = tokens.input.saturating_sub(previous.input);
                let cached = tokens.cached_input.saturating_sub(previous.cached_input);
                let write = tokens
                    .cache_write_input
                    .saturating_sub(previous.cache_write_input);
                let output = tokens.output.saturating_sub(previous.output);
                usage.cache_write += write;
                let first = !usage.saw_tokens;
                usage.saw_tokens = true;
                usage.session_has_tokens = true;
                if first {
                    usage.estimate_known = true;
                }
                usage.record_requests(tokens.requests);
                if let Some(price) = usage.model.as_ref().and_then(|m| prices.get(m)) {
                    usage.estimate += ((input.saturating_sub(cached).saturating_sub(write)
                        as f64
                        * price.input)
                        + cached as f64 * price.cached_input
                        + write as f64 * price.cache_write_input
                        + output as f64 * price.output)
                        / 1_000_000.0;
                } else {
                    usage.estimate_known = false;
                }
                usage.tokens = tokens;
            }
            if let Some(cost) = cost_usd {
                usage.session_cost = Some(cost);
                usage.reported = true;
            }
        }
        EventKind::RunCreated { run } => {
            agents.entry(run.planner).or_default().run = Some(run.id);
        }
        EventKind::TaskStatusChanged {
            run_id,
            assignee: Some(agent),
            ..
        } => {
            agents.entry(agent).or_default().run = Some(run_id);
        }
        _ => {}
    }
}

fn aggregate_agents(
    agents: &HashMap<AgentId, AgentUsage>,
    by: UsageGroup,
) -> (Vec<UsageRow>, f64) {
    let mut rows: BTreeMap<String, (UsageRow, HashSet<AgentId>)> = BTreeMap::new();
    let mut total = 0.0;
    for (&id, usage) in agents {
        if usage.sessions == 0 && !usage.reported {
            continue; // never ran
        }
        let key = match by {
            UsageGroup::Model => usage.model.clone().unwrap_or_else(|| "default".into()),
            UsageGroup::Run => usage
                .run
                .map_or_else(|| "(no run)".into(), |r| r.to_string()),
            // `by task` takes its rows from the task ledger below; the agent rows are not used.
            UsageGroup::Task => id.to_string(),
            UsageGroup::Agent => {
                if usage.name.is_empty() {
                    id.to_string()
                } else {
                    usage.name.clone()
                }
            }
        };
        let (row, ids) = rows.entry(key.clone()).or_insert_with(|| {
            (
                UsageRow {
                    key,
                    agents: 0,
                    sessions: 0,
                    cost_usd: 0.0,
                    cost_reported: false,
                    estimated_cost_usd: Some(0.0),
                    cache_write_input: 0,
                    requests: Some(0),
                    peak_context: 0,
                    run_id: None,
                    tokens: None,
                    new_input: None,
                    cached_input: None,
                    output: None,
                    rework: None,
                    minutes: None,
                    check_seconds: None,
                    tasks: Vec::new(),
                    notes: Vec::new(),
                },
                HashSet::new(),
            )
        });
        if ids.insert(id) {
            row.agents += 1;
        }
        row.sessions += usage.sessions;
        row.cost_usd += usage.closed_cost;
        row.cost_reported |= usage.reported;
        row.cache_write_input += usage.cache_write;
        row.requests = row
            .requests
            .zip(if usage.requests_known && !usage.missing_session {
                usage.requests
            } else {
                None
            })
            .map(|(a, b)| a + b);
        row.estimated_cost_usd = row
            .estimated_cost_usd
            .zip(
                if usage.saw_tokens && usage.estimate_known && !usage.missing_session {
                    Some(usage.estimate)
                } else {
                    None
                },
            )
            .map(|(a, b)| a + b);
        row.peak_context = row.peak_context.max(usage.peak_context);
        total += usage.closed_cost;
    }
    (rows.into_values().map(|(row, _)| row).collect(), total)
}

pub(crate) async fn compute(
    store: &dyn Store,
    by: UsageGroup,
    home: &Path,
) -> Result<UsageResponse, CoreError> {
    let mut responses = compute_for_groups(store, &[by], home).await?;
    responses
        .pop()
        .ok_or_else(|| CoreError::Storage("missing usage response".into()))
}

/// Computes usage reports for all requested `groups` in a single `events_since` sweep
/// and a single `prices.toml` read.
pub(crate) async fn compute_for_groups(
    store: &dyn Store,
    groups: &[UsageGroup],
    home: &Path,
) -> Result<Vec<UsageResponse>, CoreError> {
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let prices = price_table(home);
    let need_ledger = groups
        .iter()
        .any(|by| matches!(by, UsageGroup::Run | UsageGroup::Task));
    let mut agents: HashMap<AgentId, AgentUsage> = HashMap::new();
    let mut ledger = need_ledger.then(|| TaskLedger::new(prices.clone()));
    let mut after = 0;
    loop {
        let page = store.events_since(after, PAGE).await?;
        let Some(last) = page.last() else { break };
        after = last.seq;
        for event in page {
            if let Some(ledger) = ledger.as_mut() {
                ledger.apply(&event);
            }
            fold_agent_event(&mut agents, &prices, event.kind);
        }
    }
    for usage in agents.values_mut() {
        usage.close_session(false);
    }

    let mut by_run: HashMap<String, Vec<UsageRow>> = HashMap::new();
    let mut task_rows: Vec<UsageRow> = Vec::new();
    if let Some(ledger) = ledger.as_ref() {
        let need_task_rows = groups.contains(&UsageGroup::Task);
        let need_run_tasks = groups.contains(&UsageGroup::Run);
        let now = Utc::now();
        for (id, spend) in ledger.tasks() {
            if !need_task_rows && !(need_run_tasks && spend.run.is_some()) {
                continue;
            }
            let row = task_row(store, ledger, id, spend, now).await;
            if need_run_tasks && let Some(run) = spend.run {
                if need_task_rows {
                    by_run.entry(run.to_string()).or_default().push(row.clone());
                } else {
                    by_run.entry(run.to_string()).or_default().push(row);
                    continue;
                }
            }
            if need_task_rows {
                task_rows.push(row);
            }
        }
    }

    let mut responses = Vec::with_capacity(groups.len());
    for &by in groups {
        let (mut rows, total) = aggregate_agents(&agents, by);
        match by {
            UsageGroup::Run => {
                for row in &mut rows {
                    if let Some(tasks) = by_run.get(&row.key) {
                        row.tasks = tasks.clone();
                    }
                }
            }
            UsageGroup::Task => {
                rows = task_rows.clone();
            }
            UsageGroup::Agent | UsageGroup::Model => {}
        }
        responses.push(UsageResponse {
            by,
            rows,
            total_cost_usd: total,
        });
    }
    Ok(responses)
}

/// One task's row: its figures from the ledger, and its rework count from the task.
async fn task_row(
    store: &dyn Store,
    ledger: &TaskLedger,
    id: TaskId,
    spend: &TaskSpend,
    now: DateTime<Utc>,
) -> UsageRow {
    let rework = store
        .get_task(id)
        .await
        .ok()
        .map(|t| t.report.rework.len() as u32);
    let requests_known = spend.requests_seen && !spend.requests_missing;
    let mut notes = Vec::new();
    if !spend.unpriced.is_empty() {
        let models: Vec<&str> = spend.unpriced.iter().map(String::as_str).collect();
        notes.push(format!(
            "没有价格的模型，金额不计入估算：{}",
            models.join("、")
        ));
    }
    if spend.saw_usage && !requests_known {
        notes.push("agent 没有报告请求次数，请求数不计。".to_owned());
    }
    UsageRow {
        key: spend.key.clone(),
        agents: spend.agents.len() as u32,
        sessions: 0,
        cost_usd: spend.reported_usd,
        cost_reported: spend.cost_reported,
        estimated_cost_usd: (spend.saw_usage && spend.unpriced.is_empty())
            .then_some(spend.estimated_usd),
        cache_write_input: spend.cache_write_input,
        requests: requests_known.then_some(spend.requests),
        peak_context: 0,
        run_id: spend.run.map(|run| run.to_string()),
        tokens: Some(spend.tokens),
        new_input: Some(spend.input),
        cached_input: Some(spend.cached_input),
        output: Some(spend.output),
        rework,
        minutes: ledger.minutes(id, now),
        check_seconds: Some(spend.check_ms as f64 / 1000.0),
        tasks: Vec::new(),
        notes,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use crossagents_core::{Agent, AgentStatus};
    use crossagents_store_sqlite::SqliteStore;

    use super::*;

    fn agent(name: &str, model: &str) -> Agent {
        Agent {
            id: AgentId::new(),
            name_source: crossagents_core::NameSource::Chosen,
            topic: None,
            archived_at: None,
            home: std::path::PathBuf::new(),
            name: name.into(),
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

    async fn requests_for_snapshots(snapshots: &[Option<u64>]) -> Option<u64> {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let a = agent("streaming", "model");
        store
            .append_event(EventKind::AgentCreated { agent: a.clone() })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentStatusChanged {
                id: a.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            })
            .await
            .unwrap();
        for (i, requests) in snapshots.iter().enumerate() {
            store
                .append_event(EventKind::AgentUsage {
                    id: a.id,
                    used: 0,
                    size: 0,
                    cost_usd: None,
                    tokens: Some(TokenUsage {
                        output: i as u64 + 1,
                        requests: *requests,
                        ..Default::default()
                    }),
                })
                .await
                .unwrap();
        }
        let home = tempfile::tempdir().unwrap();
        compute(&store, UsageGroup::Agent, home.path())
            .await
            .unwrap()
            .rows[0]
            .requests
    }

    #[tokio::test]
    async fn streaming_before_first_request_count_is_not_unknown() {
        assert_eq!(requests_for_snapshots(&[None, Some(1)]).await, Some(1));
    }

    #[tokio::test]
    async fn no_request_count_stays_unknown() {
        assert_eq!(requests_for_snapshots(&[None, None]).await, None);
    }

    #[tokio::test]
    async fn pending_request_count_does_not_erase_previous_session() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let a = agent("streaming", "model");
        store
            .append_event(EventKind::AgentCreated { agent: a.clone() })
            .await
            .unwrap();
        let start = || EventKind::AgentStatusChanged {
            id: a.id,
            from: AgentStatus::Stopped,
            to: AgentStatus::Starting,
        };
        let snapshot = |requests| EventKind::AgentUsage {
            id: a.id,
            used: 0,
            size: 0,
            cost_usd: None,
            tokens: Some(TokenUsage {
                output: 1,
                requests,
                ..Default::default()
            }),
        };
        store.append_event(start()).await.unwrap();
        store.append_event(snapshot(Some(3))).await.unwrap();
        store.append_event(start()).await.unwrap();
        store.append_event(snapshot(None)).await.unwrap();
        let home = tempfile::tempdir().unwrap();
        let open = compute(&store, UsageGroup::Agent, home.path())
            .await
            .unwrap();
        assert_eq!(open.rows[0].requests, Some(3));
        store.append_event(start()).await.unwrap();
        let ended = compute(&store, UsageGroup::Agent, home.path())
            .await
            .unwrap();
        assert_eq!(ended.rows[0].requests, None);
        store.append_event(snapshot(Some(1))).await.unwrap();
        let next = compute(&store, UsageGroup::Agent, home.path())
            .await
            .unwrap();
        assert_eq!(next.rows[0].requests, None);
    }

    #[tokio::test]
    async fn lost_request_count_stays_unknown_without_double_counting() {
        assert_eq!(
            requests_for_snapshots(&[Some(1), None, Some(2)]).await,
            None
        );
        let mut usage = AgentUsage::default();
        for count in [Some(1), None, Some(2)] {
            usage.record_requests(count);
        }
        assert_eq!(usage.requests, Some(2));
        assert!(!usage.requests_known);
    }

    #[test]
    fn request_baseline_resets_at_session_boundary() {
        let mut usage = AgentUsage {
            sessions: 1,
            session_has_tokens: true,
            ..Default::default()
        };
        usage.record_requests(Some(3));
        usage.close_session(true);
        assert!(usage.requests_known);
        usage.sessions += 1;
        usage.session_has_tokens = true;
        usage.record_requests(None);
        usage.record_requests(Some(1));
        usage.close_session(false);
        assert_eq!(usage.requests, Some(4));
        assert!(usage.requests_known);
    }

    #[tokio::test]
    async fn sums_last_cost_per_session() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let planner = agent("boss", "opus");
        let worker = agent("w1", "haiku");
        let push = |kind| {
            let store = &store;
            async move { store.append_event(kind).await.unwrap() }
        };
        for a in [&planner, &worker] {
            push(EventKind::AgentCreated { agent: a.clone() }).await;
        }
        let start = |id| EventKind::AgentStatusChanged {
            id,
            from: AgentStatus::Stopped,
            to: AgentStatus::Starting,
        };
        let cost = |id, used, c| EventKind::AgentUsage {
            id,
            used,
            size: 1000,
            cost_usd: Some(c),
            tokens: None,
        };
        push(start(planner.id)).await;
        push(cost(planner.id, 100, 0.50)).await;
        push(cost(planner.id, 300, 1.25)).await; // cumulative within the session
        push(start(worker.id)).await;
        push(cost(worker.id, 50, 0.02)).await;
        push(start(worker.id)).await; // a second session starts from zero
        push(cost(worker.id, 70, 0.03)).await;

        let dir = tempfile::tempdir().unwrap();
        let by_agent = compute(&store, UsageGroup::Agent, dir.path()).await.unwrap();
        let planner_row = by_agent.rows.iter().find(|r| r.key == "boss").unwrap();
        let worker_row = by_agent.rows.iter().find(|r| r.key == "w1").unwrap();
        assert!((planner_row.cost_usd - 1.25).abs() < 1e-9);
        assert!((worker_row.cost_usd - 0.05).abs() < 1e-9);
        assert_eq!(worker_row.sessions, 2);
        assert_eq!(planner_row.peak_context, 300);
        assert!((by_agent.total_cost_usd - 1.30).abs() < 1e-9);

        let by_model = compute(&store, UsageGroup::Model, dir.path())
            .await
            .unwrap();
        let keys: Vec<&str> = by_model.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["haiku", "opus"]);
    }

    #[tokio::test]
    async fn estimates_only_with_model_prices_and_counts_session_deltas() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let a = agent("priced", "example/model");
        store
            .append_event(EventKind::AgentCreated { agent: a.clone() })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentStatusChanged {
                id: a.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            })
            .await
            .unwrap();
        let counts = TokenUsage {
            input: 1_000_000,
            cached_input: 200_000,
            cache_write_input: 100_000,
            output: 100_000,
            total: 1_100_000,
            requests: Some(2),
            ..Default::default()
        };
        for _ in 0..2 {
            store
                .append_event(EventKind::AgentUsage {
                    id: a.id,
                    used: 0,
                    size: 0,
                    cost_usd: Some(9.0),
                    tokens: Some(counts.clone()),
                })
                .await
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let unknown = compute(&store, UsageGroup::Agent, dir.path())
            .await
            .unwrap();
        assert_eq!(unknown.rows[0].estimated_cost_usd, None);
        std::fs::write(dir.path().join("prices.toml"), "[\"example/model\"]\ninput = 2.0\ncached_input = 1.0\ncache_write_input = 3.0\noutput = 4.0\n").unwrap();
        let priced = compute(&store, UsageGroup::Agent, dir.path())
            .await
            .unwrap();
        let row = &priced.rows[0];
        assert!((row.estimated_cost_usd.unwrap() - 2.3).abs() < 1e-9);
        assert_eq!(row.cache_write_input, 100_000);
        assert_eq!(row.requests, Some(2));
        assert_eq!(row.cost_usd, 9.0);
    }

    #[tokio::test]
    async fn agent_and_model_groups_skip_task_ledger_rows() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let a = agent("worker", "sonnet");
        store
            .append_event(EventKind::AgentCreated { agent: a.clone() })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentStatusChanged {
                id: a.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentUsage {
                id: a.id,
                used: 120,
                size: 1000,
                cost_usd: Some(0.42),
                tokens: None,
            })
            .await
            .unwrap();
        // Even with a TaskStatusChanged event in the log, Agent/Model grouping returns agent
        // usage rows with empty task lists and without touching task rows.
        let run_id = RunId::new();
        store
            .append_event(EventKind::TaskStatusChanged {
                run_id,
                id: TaskId::new(),
                key: "t1".into(),
                from: crossagents_core::TaskStatus::Pending,
                to: crossagents_core::TaskStatus::Running,
                assignee: Some(a.id),
            })
            .await
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let by_agent = compute(&store, UsageGroup::Agent, dir.path())
            .await
            .unwrap();
        assert_eq!(by_agent.rows.len(), 1);
        assert_eq!(by_agent.rows[0].key, "worker");
        assert!(by_agent.rows[0].tasks.is_empty());

        let by_model = compute(&store, UsageGroup::Model, dir.path())
            .await
            .unwrap();
        assert_eq!(by_model.rows.len(), 1);
        assert_eq!(by_model.rows[0].key, "sonnet");
        assert!(by_model.rows[0].tasks.is_empty());
    }

    struct CountingStore {
        inner: SqliteStore,
        sweeps: std::sync::atomic::AtomicUsize,
    }

    impl CountingStore {
        fn new(inner: SqliteStore) -> Self {
            Self {
                inner,
                sweeps: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn sweeps(&self) -> usize {
            self.sweeps.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl Store for CountingStore {
        async fn insert_agent(&self, agent: &Agent) -> Result<(), CoreError> {
            self.inner.insert_agent(agent).await
        }
        async fn get_agent(&self, id: AgentId) -> Result<Agent, CoreError> {
            self.inner.get_agent(id).await
        }
        async fn list_agents(&self) -> Result<Vec<Agent>, CoreError> {
            self.inner.list_agents().await
        }
        async fn delete_agent(&self, id: AgentId) -> Result<(), CoreError> {
            self.inner.delete_agent(id).await
        }
        async fn update_agent_status(&self, id: AgentId, status: AgentStatus) -> Result<(), CoreError> {
            self.inner.update_agent_status(id, status).await
        }
        async fn append_event(&self, kind: EventKind) -> Result<crossagents_core::Event, CoreError> {
            self.inner.append_event(kind).await
        }
        async fn events_since(
            &self,
            after: u64,
            limit: u32,
        ) -> Result<Vec<crossagents_core::Event>, CoreError> {
            if after == 0 {
                self.sweeps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.inner.events_since(after, limit).await
        }
        async fn latest_event_seq(&self) -> Result<u64, CoreError> {
            self.inner.latest_event_seq().await
        }
        async fn insert_run(&self, run: &crossagents_core::Run) -> Result<(), CoreError> {
            self.inner.insert_run(run).await
        }
        async fn get_run(&self, id: RunId) -> Result<crossagents_core::Run, CoreError> {
            self.inner.get_run(id).await
        }
        async fn list_runs(&self) -> Result<Vec<crossagents_core::Run>, CoreError> {
            self.inner.list_runs().await
        }
        async fn update_run(&self, run: &crossagents_core::Run) -> Result<(), CoreError> {
            self.inner.update_run(run).await
        }
        async fn insert_task(&self, task: &crossagents_core::Task) -> Result<(), CoreError> {
            self.inner.insert_task(task).await
        }
        async fn get_task(&self, id: TaskId) -> Result<crossagents_core::Task, CoreError> {
            self.inner.get_task(id).await
        }
        async fn list_tasks(&self, run_id: RunId) -> Result<Vec<crossagents_core::Task>, CoreError> {
            self.inner.list_tasks(run_id).await
        }
        async fn update_task(&self, task: &crossagents_core::Task) -> Result<(), CoreError> {
            self.inner.update_task(task).await
        }
        async fn insert_account(&self, account: &crossagents_core::Account) -> Result<(), CoreError> {
            self.inner.insert_account(account).await
        }
        async fn get_account(&self, id: &str) -> Result<crossagents_core::Account, CoreError> {
            self.inner.get_account(id).await
        }
        async fn list_accounts(&self) -> Result<Vec<crossagents_core::Account>, CoreError> {
            self.inner.list_accounts().await
        }
        async fn delete_account(&self, id: &str) -> Result<(), CoreError> {
            self.inner.delete_account(id).await
        }
    }

    #[tokio::test]
    async fn compute_for_groups_folds_agent_and_task_ledger_in_single_sweep() {
        let inner = SqliteStore::open_in_memory().await.unwrap();
        let a = agent("worker", "sonnet");
        inner
            .append_event(EventKind::AgentCreated { agent: a.clone() })
            .await
            .unwrap();
        inner
            .append_event(EventKind::AgentStatusChanged {
                id: a.id,
                from: AgentStatus::Stopped,
                to: AgentStatus::Starting,
            })
            .await
            .unwrap();
        let run_id = RunId::new();
        let task_id = TaskId::new();
        inner
            .append_event(EventKind::TaskStatusChanged {
                run_id,
                id: task_id,
                key: "t1".into(),
                from: crossagents_core::TaskStatus::Pending,
                to: crossagents_core::TaskStatus::Running,
                assignee: Some(a.id),
            })
            .await
            .unwrap();
        inner
            .append_event(EventKind::TaskStatusChanged {
                run_id,
                id: task_id,
                key: "t1".into(),
                from: crossagents_core::TaskStatus::Running,
                to: crossagents_core::TaskStatus::Merged,
                assignee: Some(a.id),
            })
            .await
            .unwrap();
        inner
            .append_event(EventKind::AgentUsage {
                id: a.id,
                used: 120,
                size: 1000,
                cost_usd: Some(0.5),
                tokens: None,
            })
            .await
            .unwrap();

        let store = CountingStore::new(inner);
        let dir = tempfile::tempdir().unwrap();

        let single_run = compute(&store, UsageGroup::Run, dir.path()).await.unwrap();
        assert_eq!(store.sweeps(), 1);
        assert_eq!(single_run.rows.len(), 1);
        assert_eq!(single_run.rows[0].tasks.len(), 1);

        let multi = compute_for_groups(&store, &[UsageGroup::Run, UsageGroup::Agent], dir.path())
            .await
            .unwrap();
        assert_eq!(store.sweeps(), 2);
        assert_eq!(multi.len(), 2);
        assert_eq!(multi[0], single_run);
        assert_eq!(multi[1].by, UsageGroup::Agent);
        assert_eq!(multi[1].rows.len(), 1);
        assert!((multi[1].rows[0].cost_usd - 0.5).abs() < 1e-9);
    }
}
