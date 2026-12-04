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
        session_open: true,
        session_has_tokens: true,
        ..Default::default()
    };
    usage.record_requests(Some(3));
    usage.close_session(true);
    assert!(usage.by_run[&None].requests_known);
    usage.start_session();
    usage.session_has_tokens = true;
    usage.record_requests(None);
    usage.record_requests(Some(1));
    usage.close_session(false);
    assert_eq!(usage.by_run[&None].requests, Some(4));
    assert!(usage.by_run[&None].requests_known);
}

#[tokio::test]
async fn sessions_keep_the_run_active_when_each_session_started() {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let a = agent("worker", "sonnet");
    store
        .append_event(EventKind::AgentCreated { agent: a.clone() })
        .await
        .unwrap();
    let run1 = RunId::new();
    let run2 = RunId::new();
    store
        .append_event(EventKind::TaskStatusChanged {
            run_id: run1,
            id: TaskId::new(),
            key: "t1".into(),
            from: crossagents_core::TaskStatus::Pending,
            to: crossagents_core::TaskStatus::Running,
            assignee: Some(a.id),
        })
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
            used: 100,
            size: 1000,
            cost_usd: Some(1.25),
            tokens: None,
        })
        .await
        .unwrap();
    store
        .append_event(EventKind::TaskStatusChanged {
            run_id: run2,
            id: TaskId::new(),
            key: "t2".into(),
            from: crossagents_core::TaskStatus::Pending,
            to: crossagents_core::TaskStatus::Running,
            assignee: Some(a.id),
        })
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
            used: 250,
            size: 1000,
            cost_usd: Some(2.75),
            tokens: None,
        })
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let by_run = compute(&store, UsageGroup::Run, dir.path()).await.unwrap();
    let r1 = by_run
        .rows
        .iter()
        .find(|r| r.key == run1.to_string())
        .unwrap();
    let r2 = by_run
        .rows
        .iter()
        .find(|r| r.key == run2.to_string())
        .unwrap();
    assert_eq!(r1.sessions, 1);
    assert!((r1.cost_usd - 1.25).abs() < 1e-9);
    assert_eq!(r2.sessions, 1);
    assert!((r2.cost_usd - 2.75).abs() < 1e-9);
    assert!((by_run.total_cost_usd - 4.00).abs() < 1e-9);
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
    let by_agent = compute(&store, UsageGroup::Agent, dir.path())
        .await
        .unwrap();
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
    async fn conversation_activity(&self) -> Result<std::collections::HashMap<AgentId, chrono::DateTime<chrono::Utc>>, CoreError> {
        self.inner.conversation_activity().await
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
            self.sweeps
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
