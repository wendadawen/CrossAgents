mod egress_and_crud;
mod judge;
mod lifecycle;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use crossagents_core::{
    Account, AccountProvider, AccountStatus, Agent, AgentId, AgentStatus, CoreError, DataSource,
    Event, EventBus, EventKind, LoginCommand, ModelInfo, RateLimits, RateWindow, SessionUsage,
    Store,
};
use crossagents_store_sqlite::SqliteStore;

pub(super) fn status(logged_in: bool, used: Option<f64>, note: Option<&str>) -> AccountStatus {
    AccountStatus {
        logged_in,
        auth_mode: None,
        email: None,
        plan: Some("pro".into()),
        subscription_until: None,
        rate_limits: used
            .map(|used_percent| RateWindow {
                name: "five_hour".into(),
                used_percent,
                window_seconds: Some(5 * 3600),
                resets_at: None,
                remaining: None,
                total: None,
            })
            .into_iter()
            .collect(),
        limit_reached: false,
        credits: None,
        limits: Vec::new(),
        reset_credits: Vec::new(),
        source: Some(DataSource::Live),
        as_of: Some(Utc::now()),
        note: note.map(str::to_owned),
        login_unknown: false,
    }
}

/// A provider whose login tool prints a page and stops, as `agent login` does once the
/// page is done. `logged_in` is what its account reports afterwards.
pub(super) struct PrintLogin {
    pub(super) logged_in: bool,
    pub(super) url: &'static str,
}

#[async_trait::async_trait]
impl AccountProvider for PrintLogin {
    fn name(&self) -> &str {
        "test-provider"
    }
    fn default_home(&self) -> Option<PathBuf> {
        None
    }
    async fn status(&self, _account: &Account) -> AccountStatus {
        AccountStatus {
            logged_in: self.logged_in,
            auth_mode: None,
            email: None,
            plan: None,
            subscription_until: None,
            rate_limits: Vec::new(),
            limit_reached: false,
            credits: None,
            limits: Vec::new(),
            reset_credits: Vec::new(),
            source: Some(DataSource::Live),
            as_of: Some(Utc::now()),
            note: None,
            login_unknown: false,
        }
    }
    async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }
    async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
        if self.url == "models-test" {
            vec![ModelInfo {
                id: "restored".into(),
                name: "restored".into(),
                description: None,
                context_window: None,
                credit_multiplier: None,
                speeds: Vec::new(),
                efforts: None,
            }]
        } else {
            Vec::new()
        }
    }
    fn login_command(&self, _account: &Account) -> LoginCommand {
        // `echo` on either system: the tool writes the link to stdout and exits.
        let command = if cfg!(windows) {
            vec![
                "cmd.exe".into(),
                "/c".into(),
                format!("echo Open this page: {}", self.url),
            ]
        } else {
            vec![
                "sh".into(),
                "-c".into(),
                format!("echo 'Open this page: {}'", self.url),
            ]
        };
        LoginCommand {
            command,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            serves: None,
            opens_browser: false,
        }
    }
    fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
        Vec::new()
    }
}

pub(super) async fn wait_for_login(
    events: &mut tokio::sync::broadcast::Receiver<Event>,
) -> (Option<String>, Option<bool>) {
    let mut url = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("the login should finish")
            .expect("the bus should stay up");
        match event.kind {
            EventKind::AccountLoginPending { url: pending, .. } => url = pending,
            EventKind::AccountLoginFinished { ok, message, .. } => {
                if !ok {
                    eprintln!("login failed: {message:?}");
                }
                return (url, Some(ok));
            }
            _ => {}
        }
    }
}

/// A provider whose login state can be flipped between reads (and whose status reads are
/// counted), for the login-risk wiring.
pub(super) struct FlipLogin {
    pub(super) logged_in: Arc<AtomicBool>,
    pub(super) reads: Arc<AtomicUsize>,
    pub(super) base: PrintLogin,
}

impl FlipLogin {
    pub(super) fn new(logged_in: bool) -> Self {
        Self {
            logged_in: Arc::new(AtomicBool::new(logged_in)),
            reads: Arc::new(AtomicUsize::new(0)),
            base: PrintLogin { logged_in, url: "" },
        }
    }

    pub(super) fn set(&self, logged_in: bool) {
        self.logged_in.store(logged_in, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl AccountProvider for FlipLogin {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn default_home(&self) -> Option<PathBuf> {
        self.base.default_home()
    }
    async fn status(&self, account: &Account) -> AccountStatus {
        self.reads.fetch_add(1, Ordering::SeqCst);
        AccountStatus {
            logged_in: self.logged_in.load(Ordering::SeqCst),
            ..self.base.status(account).await
        }
    }
    async fn sessions(&self, account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        self.base.sessions(account).await
    }
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        self.base.models(account).await
    }
    fn login_command(&self, account: &Account) -> LoginCommand {
        self.base.login_command(account)
    }
    fn agent_env(&self, account: &Account) -> Vec<(String, String)> {
        self.base.agent_env(account)
    }
}

pub(super) struct GatedModels {
    pub(super) name: &'static str,
    pub(super) home: Option<PathBuf>,
    pub(super) status_gate: Option<Arc<tokio::sync::Semaphore>>,
    pub(super) reads: AtomicUsize,
    pub(super) gate: tokio::sync::Semaphore,
}

#[async_trait::async_trait]
impl AccountProvider for GatedModels {
    fn name(&self) -> &str {
        self.name
    }
    fn default_home(&self) -> Option<PathBuf> {
        self.home.clone()
    }
    async fn status(&self, account: &Account) -> AccountStatus {
        if let Some(gate) = &self.status_gate {
            gate.acquire().await.unwrap().forget();
        }
        PrintLogin {
            logged_in: true,
            url: "",
        }
        .status(account)
        .await
    }
    async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }
    async fn models(&self, account: &Account) -> Vec<ModelInfo> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.gate.acquire().await.unwrap().forget();
        let id = account.label.clone();
        vec![ModelInfo {
            id: id.clone(),
            name: id,
            description: None,
            context_window: None,
            credit_multiplier: None,
            speeds: vec![crossagents_core::ModelSpeed {
                id: "priority".into(),
                name: "Fast".into(),
            }],
            efforts: Some(vec!["low".into(), "high".into()]),
        }]
    }
    fn login_command(&self, _: &Account) -> LoginCommand {
        panic!("no login in model test")
    }
    fn agent_env(&self, _: &Account) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// A provider whose login tool stays alive until it is stopped, like a browser login.
pub(super) struct BrowserLogin(pub(super) Arc<AtomicBool>);

#[async_trait::async_trait]
impl AccountProvider for BrowserLogin {
    fn name(&self) -> &str {
        "mock-browser"
    }
    fn default_home(&self) -> Option<PathBuf> {
        None
    }
    async fn status(&self, _account: &Account) -> AccountStatus {
        AccountStatus {
            logged_in: self.0.load(Ordering::SeqCst),
            auth_mode: None,
            email: None,
            plan: None,
            subscription_until: None,
            rate_limits: Vec::new(),
            limit_reached: false,
            credits: None,
            limits: Vec::new(),
            reset_credits: Vec::new(),
            source: Some(DataSource::Live),
            as_of: Some(Utc::now()),
            note: None,
            login_unknown: false,
        }
    }
    async fn sessions(&self, _account: &Account) -> Result<Vec<SessionUsage>, CoreError> {
        Ok(Vec::new())
    }
    async fn models(&self, _account: &Account) -> Vec<ModelInfo> {
        Vec::new()
    }
    fn login_command(&self, _account: &Account) -> LoginCommand {
        let command = if cfg!(windows) {
            vec![
                "cmd.exe".into(),
                "/c".into(),
                "ping -n 60 127.0.0.1 >nul".into(),
            ]
        } else {
            vec!["sh".into(), "-c".into(), "sleep 60".into()]
        };
        LoginCommand {
            command,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            serves: None,
            opens_browser: true,
        }
    }
    fn agent_env(&self, _account: &Account) -> Vec<(String, String)> {
        Vec::new()
    }
}

pub(super) async fn wait_for(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "a background status read stalled"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(super) async fn accounts_with(
    provider: PrintLogin,
) -> (
    Arc<super::Accounts>,
    Arc<EventBus>,
    tempfile::TempDir,
    Account,
) {
    accounts_with_any(Arc::new(provider)).await
}

pub(super) async fn accounts_with_any(
    provider: Arc<dyn AccountProvider>,
) -> (
    Arc<super::Accounts>,
    Arc<EventBus>,
    tempfile::TempDir,
    Account,
) {
    let provider_name = provider.name().to_owned();
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
    let bus = Arc::new(EventBus::new(store.clone()));
    let accounts = Arc::new(super::Accounts::new(
        bus.clone(),
        vec![provider],
        dir.path().join("accounts"),
    ));
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: format!("{provider_name}-work"),
        provider: provider_name.clone(),
        label: "work".into(),
        home: dir
            .path()
            .join("accounts")
            .join(format!("{provider_name}-work")),
        created_at: Utc::now(),
    };
    store.insert_account(&account).await.unwrap();
    (accounts, bus, dir, account)
}

/// An agent bound to `account`, as a bound teammate is written.
pub(super) async fn worker_on(
    bus: &Arc<EventBus>,
    dir: &tempfile::TempDir,
    account: &Account,
    status: AgentStatus,
) -> Agent {
    worker_named(bus, dir, account, "worker", status).await
}

/// An agent with a caller-chosen name bound to `account`.
pub(super) async fn worker_named(
    bus: &Arc<EventBus>,
    dir: &tempfile::TempDir,
    account: &Account,
    name: &str,
    status: AgentStatus,
) -> Agent {
    let agent = Agent {
        id: AgentId::new(),
        name: name.into(),
        name_source: Default::default(),
        plugin: "test-provider".into(),
        driver: None,
        model: None,
        home: dir.path().join(name),
        cwd: dir.path().join(name),
        config: serde_json::json!({ "account": account.id }),
        status,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        topic: None,
        archived_at: None,
    };
    bus.store().insert_agent(&agent).await.unwrap();
    agent
}

pub(super) fn refused(reason: &str) -> RateLimits {
    RateLimits {
        reached: Some(reason.to_owned()),
        ..Default::default()
    }
}
