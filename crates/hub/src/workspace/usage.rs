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
pub(crate) async fn price_table(home: &Path) -> Prices {
    tokio::fs::read_to_string(home.join("prices.toml"))
        .await
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default()
}

const PAGE: u32 = 1000;

#[derive(Default)]
struct UsageBucket {
    sessions: u32,
    closed_cost: f64,
    reported: bool,
    peak_context: u64,
    cache_write: u64,
    requests: Option<u64>,
    requests_known: bool,
    requests_lost: bool,
    estimate: f64,
    estimate_lost: bool,
    saw_tokens: bool,
    missing_session: bool,
}

impl UsageBucket {
    fn estimate_known(&self) -> bool {
        self.saw_tokens && !self.estimate_lost
    }

    fn fold_into_row(&self, id: AgentId, row: &mut UsageRow, ids: &mut HashSet<AgentId>) {
        if ids.insert(id) {
            row.agents += 1;
        }
        row.sessions += self.sessions;
        row.cost_usd += self.closed_cost;
        row.cost_reported |= self.reported;
        row.cache_write_input += self.cache_write;
        row.requests = row
            .requests
            .zip(if self.requests_known && !self.missing_session {
                self.requests
            } else {
                None
            })
            .map(|(a, b)| a + b);
        row.estimated_cost_usd = row
            .estimated_cost_usd
            .zip(
                if self.saw_tokens && self.estimate_known() && !self.missing_session {
                    Some(self.estimate)
                } else {
                    None
                },
            )
            .map(|(a, b)| a + b);
        row.peak_context = row.peak_context.max(self.peak_context);
    }
}

#[derive(Default)]
struct AgentUsage {
    name: String,
    model: Option<String>,
    active_run: Option<RunId>,
    current_run: Option<RunId>,
    by_run: HashMap<Option<RunId>, UsageBucket>,
    session_open: bool,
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
}

impl AgentUsage {
    fn start_session(&mut self) {
        self.close_session(true);
        self.session_open = true;
        self.current_run = self.active_run;
    }

    fn assign_run(&mut self, run_id: RunId) {
        self.active_run = Some(run_id);
        if self.current_run.is_none() {
            self.current_run = Some(run_id);
        }
    }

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
        let has_data = self.session_open
            || self.reported
            || self.saw_tokens
            || self.peak_context > 0
            || self.session_cost.is_some();
        if !has_data {
            return;
        }
        let cost = self.session_cost.take().unwrap_or(0.0);
        let bucket = self.by_run.entry(self.current_run).or_default();
        if self.session_open {
            bucket.sessions += 1;
            if !self.session_has_tokens {
                bucket.missing_session = true;
            }
            if ended && self.session_has_tokens && self.session_requests.is_none() {
                self.requests_lost = true;
                self.requests_known = false;
            }
        }
        bucket.closed_cost += cost;
        bucket.reported |= self.reported;
        bucket.peak_context = bucket.peak_context.max(self.peak_context);
        bucket.cache_write += self.cache_write;
        if self.requests_lost {
            bucket.requests_lost = true;
            bucket.requests_known = false;
        } else if self.requests_known {
            bucket.requests = Some(bucket.requests.unwrap_or(0) + self.requests.unwrap_or(0));
            bucket.requests_known = !bucket.requests_lost;
        }
        bucket.saw_tokens |= self.saw_tokens;
        bucket.estimate += self.estimate;
        if self.saw_tokens && !self.estimate_known {
            bucket.estimate_lost = true;
        }

        self.session_open = false;
        self.reported = false;
        self.peak_context = 0;
        self.tokens = TokenUsage::default();
        self.cache_write = 0;
        self.requests = None;
        self.requests_known = false;
        self.requests_lost = false;
        self.session_requests = None;
        self.estimate = 0.0;
        self.estimate_known = false;
        self.saw_tokens = false;
        self.session_has_tokens = false;
    }
}

fn fold_agent_event(agents: &mut HashMap<AgentId, AgentUsage>, prices: &Prices, kind: EventKind) {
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
            agents.entry(id).or_default().start_session();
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
                    usage.estimate += ((input.saturating_sub(cached).saturating_sub(write) as f64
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
            agents.entry(run.planner).or_default().assign_run(run.id);
        }
        EventKind::TaskStatusChanged {
            run_id,
            assignee: Some(agent),
            ..
        } => {
            agents.entry(agent).or_default().assign_run(run_id);
        }
        _ => {}
    }
}

fn aggregate_agents(agents: &HashMap<AgentId, AgentUsage>, by: UsageGroup) -> (Vec<UsageRow>, f64) {
    let mut rows: BTreeMap<String, (UsageRow, HashSet<AgentId>)> = BTreeMap::new();
    let mut total = 0.0;
    for (&id, usage) in agents {
        for (&run, bucket) in &usage.by_run {
            if bucket.sessions == 0 && !bucket.reported {
                continue; // never ran
            }
            let key = match by {
                UsageGroup::Model => usage.model.clone().unwrap_or_else(|| "default".into()),
                UsageGroup::Run => run.map_or_else(|| "(no run)".into(), |r| r.to_string()),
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
            bucket.fold_into_row(id, row, ids);
            total += bucket.closed_cost;
        }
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
    let prices = price_table(home).await;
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
        let run_ids: HashSet<RunId> = ledger
            .tasks()
            .filter(|(_, spend)| need_task_rows || (need_run_tasks && spend.run.is_some()))
            .filter_map(|(_, spend)| spend.run)
            .collect();
        let prefetched = futures::future::join_all(run_ids.into_iter().map(|run_id| async move {
            (run_id, store.list_tasks(run_id).await)
        }))
        .await;
        let mut rework_by_task: HashMap<TaskId, u32> = HashMap::new();
        let mut fetched_runs: HashSet<RunId> = HashSet::new();
        for (run_id, result) in prefetched {
            if let Ok(tasks) = result {
                fetched_runs.insert(run_id);
                for task in tasks {
                    rework_by_task.insert(task.id, task.report.rework.len() as u32);
                }
            }
        }
        let now = Utc::now();
        for (id, spend) in ledger.tasks() {
            if !need_task_rows && !(need_run_tasks && spend.run.is_some()) {
                continue;
            }
            let row = task_row(
                store,
                ledger,
                id,
                spend,
                now,
                &rework_by_task,
                &fetched_runs,
            )
            .await;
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

/// One task's row: its figures from the ledger, and its rework count from pre-fetched run tasks.
async fn task_row(
    store: &dyn Store,
    ledger: &TaskLedger,
    id: TaskId,
    spend: &TaskSpend,
    now: DateTime<Utc>,
    rework_by_task: &HashMap<TaskId, u32>,
    fetched_runs: &HashSet<RunId>,
) -> UsageRow {
    let rework = if let Some(&count) = rework_by_task.get(&id) {
        Some(count)
    } else if spend.run.is_some_and(|r| fetched_runs.contains(&r)) {
        None
    } else {
        store
            .get_task(id)
            .await
            .ok()
            .map(|t| t.report.rework.len() as u32)
    };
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
#[path = "tests_usage.rs"]
mod tests;
