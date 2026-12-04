//! A hub with the mock agent registered as plugin `mock`, plus an event watcher.

// Every test binary compiles this module on its own and uses a different subset of it
// so any unused helper would warn in some binary. Domain fixtures are shared by
// the scenarios that exercise those protocols and components.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use crossagents_api_types::{Agent, Event, EventKind, RunStatus, TaskStatus};
use crossagents_core::{AgentId, CoreError, MessageId, Run, RunId, Task, TaskId};
use crossagents_hub::{HubConfig, Paths, RunningHub};
use crossagents_plugins::PluginConfig;
use futures::StreamExt;
use reqwest::{Client, Response};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

pub const MOCK_AGENT: &str = env!("CARGO_BIN_EXE_crossagents-mock-agent");

pub mod approval;
pub mod cli;
pub mod continuation;
pub mod git;
pub mod host;
pub mod mcp;
pub mod native;
pub mod review;
pub mod transcript;
pub mod work;

/// How long a test waits for something that does come (an event, a status, a process).
///
/// Generous by default (90 s) so that a loaded machine is not a failure; set
/// `CROSSAGENTS_TEST_WAIT_SECS` to change it.
pub fn wait_limit() -> Duration {
    static SECS: OnceLock<u64> = OnceLock::new();
    Duration::from_secs(*SECS.get_or_init(|| {
        std::env::var("CROSSAGENTS_TEST_WAIT_SECS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&s| s > 0)
            .unwrap_or(90)
    }))
}

/// How many tests of this binary may have hubs running at once: half the machine's
/// parallelism (at least 2, capped at 2 on macOS so concurrent subprocesses do not trigger
/// Gatekeeper/XProtect stalls), or `CROSSAGENTS_TEST_HUBS` when explicitly set. Each hub
/// runs agents, git and MCP processes; 22 at once on Windows made single runs take longer
/// than any wait.
fn hub_slots() -> &'static Arc<Semaphore> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| {
        let n = std::env::var("CROSSAGENTS_TEST_HUBS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| {
                let default_slots = std::thread::available_parallelism()
                    .map(|n| n.get() / 2)
                    .unwrap_or(2)
                    .max(2);
                if cfg!(target_os = "macos") {
                    default_slots.min(2)
                } else {
                    default_slots
                }
            });
        Arc::new(Semaphore::new(n))
    })
}

/// A slot among the hubs that may run at once (see [`hub_slots`]); released when the last
/// hub of the test holding it is dropped.
///
/// A test is one thread, and one test may hold several hubs at a time (a restart on the
/// same home starts the next hub before the last one's remains are dropped): hubs started
/// on a thread that holds a slot share it, so a test never waits for itself.
#[derive(Clone)]
pub struct HubPermit(Arc<OwnedSemaphorePermit>);

thread_local! {
    static HELD: RefCell<Weak<OwnedSemaphorePermit>> = const { RefCell::new(Weak::new()) };
}

/// Takes a hub slot for this test (waiting for one if all are taken), or shares the one
/// it already holds. Call it before starting a hub and keep it as long as the hub.
pub async fn hub_permit() -> HubPermit {
    if let Some(held) = HELD.with(|h| h.borrow().upgrade()) {
        return HubPermit(held);
    }
    let permit = Arc::new(
        hub_slots()
            .clone()
            .acquire_owned()
            .await
            .expect("the hub slots are never closed"),
    );
    HELD.with(|h| *h.borrow_mut() = Arc::downgrade(&permit));
    HubPermit(permit)
}

pub struct TestHub {
    pub hub: RunningHub,
    pub client: Client,
    pub base: String,
    pub paths: Paths,
    pub home: tempfile::TempDir,
    /// Declared last: released after the hub is dropped.
    pub permit: HubPermit,
}

/// The plugins of `config` that run on accounts (`claude`, `codex`): an agent of one
/// of them refuses to start without an account, so a test that points one at the mock agent
/// gets an account to run on.
fn managed_plugins(config: &HubConfig) -> Vec<&'static str> {
    ["claude", "codex"]
        .into_iter()
        .filter(|name| config.plugins.contains_key(*name))
        .collect()
}

/// An account of its own, with a home under `home`, for each of `plugins` that has none yet.
pub async fn seed_accounts(hub: &RunningHub, home: &std::path::Path, plugins: &[&str]) {
    let store = hub.bus.store();
    let existing = store.list_accounts().await.unwrap();
    for plugin in plugins {
        if existing.iter().any(|a| a.provider == *plugin) {
            continue;
        }
        let account = crossagents_core::Account {
            api: None,
            egress: None,
            proxy: None,
            id: format!("test-{plugin}"),
            provider: (*plugin).to_owned(),
            label: format!("test {plugin}"),
            home: home.join("test-accounts").join(plugin),
            created_at: chrono::Utc::now(),
        };
        std::fs::create_dir_all(&account.home).unwrap();
        store.insert_account(&account).await.unwrap();
    }
}

pub fn mock_plugins() -> BTreeMap<String, PluginConfig> {
    let mut plugins = BTreeMap::new();
    plugins.insert(
        "mock".to_owned(),
        PluginConfig {
            command: vec![MOCK_AGENT.to_owned()],
            models: vec!["mock-opus".into(), "mock-haiku".into()],
            model_env: None,
            ..PluginConfig::default()
        },
    );
    plugins
}

/// The `crossagents` binary (it serves `crossagents mcp`).
pub fn crossagents_bin() -> std::path::PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let path = std::path::Path::new(MOCK_AGENT)
        .with_file_name(format!("crossagents{}", std::env::consts::EXE_SUFFIX));
    // A stale binary would serve outdated tools, but a fresh one is not worth building
    // again: `cargo build -p crossagents-cli` resolves features for that package alone,
    // while `cargo test --workspace` resolves them for the whole workspace, so each one
    // rebuilds what the other made — about a minute each way on Windows, inside a suite
    // whose check has 600 s for all of it. What the test build just made is what we want.
    BUILT.call_once(|| {
        if built_with_sources(&path) {
            return;
        }
        let status = std::process::Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "crossagents-cli"])
            .status()
            .unwrap();
        assert!(status.success(), "cannot build crossagents");
    });
    path
}

/// `bin` is at least as new as every `.rs` and `Cargo.toml` under `crates/` (and the
/// workspace's manifests), so a build would change nothing.
fn built_with_sources(bin: &std::path::Path) -> bool {
    let Ok(bin_time) = std::fs::metadata(bin).and_then(|m| m.modified()) else {
        return false;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let newer = |path: &std::path::Path| {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|time| time > bin_time)
    };
    if newer(&root.join("Cargo.toml")) || newer(&root.join("Cargo.lock")) {
        return false;
    }
    let mut dirs = vec![root.join("crates")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                // Test sources do not go into the binary.
                if entry.file_name() != "tests" {
                    dirs.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext == "rs" || ext == "toml")
                && newer(&path)
            {
                return false;
            }
        }
    }
    true
}

/// A temporary directory named as the hub names it: resolved, since the hub stores the
/// directories it is given canonicalized. macOS's temp dir is a link (`/var` →
/// `/private/var`), so a plain `tempfile::tempdir()` path never equals what the hub reports.
/// Windows keeps the plain one: canonicalizing there gives a `\\?\` path the hub does not
/// use either.
fn tempdir() -> tempfile::TempDir {
    #[cfg(windows)]
    return tempfile::tempdir().unwrap();
    #[cfg(not(windows))]
    tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

/// A git repository with one commit.
pub fn git_repo() -> tempfile::TempDir {
    git_repo_with_files(&[])
}

/// A git repository whose initial commit also contains the given fixture files.
pub fn git_repo_with_files(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempdir();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("README.md"), "test repo\n").unwrap();
    for &(name, contents) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "-m",
        "init",
    ]);
    dir
}

impl TestHub {
    /// Execute an in-process fixture call through the Hub's orchestrator admission,
    /// preserving the original CoreError from either admission or execution.
    pub async fn execute_tool(
        &self,
        caller: &Agent,
        name: &str,
        input: Value,
    ) -> Result<Value, CoreError> {
        let admitted = self
            .hub
            .orchestrator
            .admit_tool(caller, name)
            .await
            .map_err(|(error, _)| error)?;
        admitted.execute(input).await.0
    }

    pub async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    /// Starts a hub after `adjust` has changed its config.
    pub async fn start_with(adjust: impl FnOnce(&mut HubConfig)) -> Self {
        Self::start_in(tempdir(), adjust).await
    }

    pub async fn start_in(home: tempfile::TempDir, adjust: impl FnOnce(&mut HubConfig)) -> Self {
        let paths = Paths::new(home.path());
        let mut config = HubConfig::new(paths.clone(), 0);
        config.plugins = mock_plugins();
        config.mcp_command = Some(vec![
            crossagents_bin().display().to_string(),
            "mcp".to_owned(),
        ]);
        adjust(&mut config);
        let managed = managed_plugins(&config);
        let _cleanup = config.runtime_host.as_ref()
            .map(|_| host::PanicHostCleanup::new(paths.runtimes()));
        let permit = hub_permit().await;
        let hub = crossagents_hub::start(config).await.unwrap();
        seed_accounts(&hub, home.path(), &managed).await;
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client: Client::new(),
            base,
            paths,
            home,
            permit,
        }
    }

    pub async fn get(&self, path: &str) -> Response {
        self.client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.hub.token)
            .send()
            .await
            .unwrap()
    }

    pub async fn post(&self, path: &str, body: Value) -> Response {
        self.client
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.hub.token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    pub async fn get_json(&self, path: &str) -> Value {
        self.get(path).await.json().await.unwrap()
    }

    pub async fn post_json(&self, path: &str, body: Value) -> Value {
        self.post(path, body).await.json().await.unwrap()
    }

    /// Asserts the exact HTTP contract, retaining the response for further assertions.
    pub async fn post_expect(&self, path: &str, body: Value, status: u16) -> Response {
        let response = self.post(path, body).await;
        assert_eq!(
            response.status(),
            status,
            "{path}: {}",
            response.text().await.unwrap()
        );
        response
    }

    pub async fn post_json_expect(&self, path: &str, body: Value, status: u16) -> Value {
        self.post_expect(path, body, status)
            .await
            .json()
            .await
            .unwrap()
    }

    pub async fn land(&self, id: impl std::fmt::Display, mode: &str) -> Value {
        self.post_json_expect(&format!("/v1/runs/{id}/land"), json!({"mode": mode}), 200)
            .await
    }

    pub async fn finish(&self, id: impl std::fmt::Display, summary: &str) -> Value {
        self.post_json_expect(
            &format!("/v1/runs/{id}/finish"),
            json!({"summary": summary}),
            200,
        )
        .await
    }

    pub async fn transcript(&self, agent: impl std::fmt::Display) -> Value {
        self.get_json(&format!("/v1/agents/{agent}/transcript"))
            .await
    }

    /// Reads the real run-detail API without changing its wire representation.
    pub async fn run_detail(&self, id: impl std::fmt::Display) -> Value {
        self.get_json(&format!("/v1/runs/{id}")).await
    }

    pub async fn run(&self, id: RunId) -> Run {
        self.hub.bus.store().get_run(id).await.unwrap()
    }

    pub async fn task(&self, id: TaskId) -> Task {
        self.hub.bus.store().get_task(id).await.unwrap()
    }

    pub async fn cancel(&self, agent: AgentId) {
        self.post_expect(&format!("/v1/agents/{agent}/cancel"), json!({}), 204)
            .await;
    }

    /// Stops the real session and its process without releasing its task claim.
    pub async fn stop_agent(&self, agent: AgentId) {
        self.post_expect(&format!("/v1/agents/{agent}/stop"), json!({}), 204)
            .await;
        assert_eq!(self.agent(agent).await.status, crossagents_core::AgentStatus::Stopped);
    }

    pub async fn tasks(&self, id: RunId) -> Vec<Task> {
        self.hub.bus.store().list_tasks(id).await.unwrap()
    }

    pub async fn send_id(&self, agent: AgentId, text: &str) -> MessageId {
        message_id(&self.send(agent, text).await)
    }

    /// Stop only the Hub, preserving the on-disk home for a fresh instance.
    pub async fn leave(self) -> tempfile::TempDir {
        self.hub.shutdown();
        self.hub.wait().await.unwrap();
        self.home
    }

    /// Restarts the default Hub using the same durable home.
    pub async fn restart(self) -> Self {
        let Self {
            hub,
            client,
            paths,
            home,
            permit,
            ..
        } = self;
        hub.shutdown();
        hub.wait().await.unwrap();
        let mut config = HubConfig::new(paths.clone(), 0);
        config.plugins = mock_plugins();
        config.mcp_command = Some(vec![crossagents_bin().display().to_string(), "mcp".into()]);
        let hub = crossagents_hub::start(config).await.unwrap();
        let base = format!("http://{}", hub.addr);
        Self {
            hub,
            client,
            base,
            paths,
            home,
            permit,
        }
    }

    pub async fn delete(&self, path: &str) -> Response {
        self.client
            .delete(format!("{}{path}", self.base))
            .bearer_auth(&self.hub.token)
            .send()
            .await
            .unwrap()
    }

    pub async fn add_agent(&self, name: &str, model: Option<&str>) -> Agent {
        let cwd = self.home.path().to_path_buf();
        self.add_agent_in(name, model, &cwd).await
    }

    pub async fn add_agent_in(
        &self,
        name: &str,
        model: Option<&str>,
        cwd: &std::path::Path,
    ) -> Agent {
        self.add_session_in(name, model, cwd, false).await
    }

    pub async fn add_team_agent_in(
        &self,
        name: &str,
        model: Option<&str>,
        cwd: &std::path::Path,
    ) -> Agent {
        self.add_session_in(name, model, cwd, true).await
    }

    pub async fn add_team_agent(&self, name: &str, model: Option<&str>) -> Agent {
        self.add_team_agent_in(name, model, self.home.path()).await
    }

    async fn add_session_in(
        &self,
        name: &str,
        model: Option<&str>,
        cwd: &std::path::Path,
        team: bool,
    ) -> Agent {
        let resp = self
            .post(
                if team {
                    "/v1/team-agents"
                } else {
                    "/v1/agents"
                },
                json!({
                    "name": name, "plugin": "mock", "model": model,
                    "cwd": cwd.display().to_string(),
                }),
            )
            .await;
        assert_eq!(resp.status(), 201, "{}", resp.text().await.unwrap());
        resp.json().await.unwrap()
    }

    pub async fn agent(&self, key: impl std::fmt::Display) -> Agent {
        let resp = self.get(&format!("/v1/agents/{key}")).await;
        assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
        resp.json().await.unwrap()
    }

    pub async fn send(&self, agent: impl std::fmt::Display, text: &str) -> Value {
        let resp = self
            .post(
                &format!("/v1/agents/{agent}/messages"),
                json!({ "text": text }),
            )
            .await;
        assert_eq!(resp.status(), 202, "{}", resp.text().await.unwrap());
        resp.json().await.unwrap()
    }

    /// Reads SSE events from `/v1/events` (pass `""` for the full history).
    pub async fn events(&self, query: &str) -> Vec<Event> {
        let path = if query.is_empty() {
            "/v1/events?since=0&follow=false".to_owned()
        } else {
            format!("/v1/events?{query}")
        };
        let text = self.get(&path).await.text().await.unwrap();
        parse_sse_events(&text)
    }

    /// Starts collecting events published from now on.
    pub async fn watch(&self) -> Watcher {
        let resp = self
            .client
            .get(format!("{}/v1/events?live=true", self.base))
            .bearer_auth(&self.hub.token)
            .send()
            .await
            .unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut bytes = resp.bytes_stream();
            let mut buf = String::new();
            while let Some(Ok(chunk)) = bytes.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(end) = buf.find("\n\n") {
                    let block: String = buf.drain(..end + 2).collect();
                    for event in parse_sse_events(&block) {
                        let _ = tx.send(event);
                    }
                }
            }
        });
        Watcher {
            rx,
            seen: Vec::new(),
            claimed: Default::default(),
        }
    }
}

fn parse_sse_events(body: &str) -> Vec<Event> {
    body.lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str(d.trim_start()).ok())
        .collect()
}

pub fn turn_completed(e: &Event) -> bool {
    matches!(e.kind, EventKind::AgentTurnCompleted { .. })
}

pub fn started(id: MessageId) -> impl Fn(&Event) -> bool {
    move |event| matches!(event.kind, EventKind::AgentTurnStarted { message_id, .. } if message_id == id)
}

pub fn completed(id: MessageId) -> impl Fn(&Event) -> bool {
    move |event| matches!(event.kind, EventKind::AgentTurnCompleted { message_id, .. } if message_id == id)
}

pub fn agent_completed(id: AgentId) -> impl Fn(&Event) -> bool {
    move |event| matches!(event.kind, EventKind::AgentTurnCompleted { id: agent, .. } if agent == id)
}

pub fn agent_idle(id: AgentId) -> impl Fn(&Event) -> bool {
    move |event| matches!(event.kind, EventKind::AgentStatusChanged { id: agent, to: crossagents_core::AgentStatus::Idle, .. } if agent == id)
}

pub fn agent_started(id: AgentId) -> impl Fn(&Event) -> bool {
    move |event| matches!(event.kind, EventKind::AgentTurnStarted { id: agent, .. } if agent == id)
}

pub fn output_contains(needle: &str) -> impl Fn(&Event) -> bool + '_ {
    move |event| matches!(&event.kind, EventKind::AgentOutput { text, .. } if text.contains(needle))
}

pub fn message_id(body: &Value) -> MessageId {
    body["message_id"].as_str().unwrap().parse().unwrap()
}

pub fn run_status_is(id: &str, want: RunStatus) -> impl Fn(&Event) -> bool {
    let id = id.to_owned();
    move |e| {
        matches!(&e.kind, EventKind::RunStatusChanged { id: rid, to, .. }
            if rid.to_string() == id && *to == want)
    }
}

pub fn task_is(key: &'static str, want: TaskStatus) -> impl Fn(&Event) -> bool {
    move |e| matches!(&e.kind, EventKind::TaskStatusChanged { key: k, to, .. } if k == key && *to == want)
}

pub fn call(tool: &str, args: Value) -> String {
    format!("[call {tool} {args}]")
}

/// Route a mock directive to only the chosen agent model.
pub fn model_call(model: &str, tool: &str, args: Value) -> String {
    call(tool, args).replacen("[call ", &format!("[call#{model} "), 1)
}

pub fn pid_in(output: &str) -> String {
    output
        .split("pid=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no pid in {output}"))
        .to_owned()
}

pub async fn setup_lead(repo: &std::path::Path) -> (TestHub, crossagents_core::AgentId) {
    let t = TestHub::start().await;
    let boss = t.add_team_agent_in("boss", Some("opus"), repo).await;
    (t, boss.id)
}

/// Add the usual planner and worker to an already configured Hub.
pub async fn add_team(t: &TestHub, repo: &std::path::Path) -> (AgentId, AgentId) {
    let boss = t.add_team_agent_in("boss", Some("opus"), repo).await;
    let coder = t.add_team_agent_in("coder", Some("haiku"), repo).await;
    (boss.id, coder.id)
}

pub async fn setup_team(
    repo: &std::path::Path,
) -> (
    TestHub,
    crossagents_core::AgentId,
    crossagents_core::AgentId,
) {
    let t = TestHub::start().await;
    let (boss, coder) = add_team(&t, repo).await;
    (t, boss, coder)
}

pub async fn until_gone(dir: &std::path::Path) {
    let deadline = tokio::time::Instant::now() + wait_limit();
    loop {
        if !dir.exists() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} is still there",
            dir.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub struct Watcher {
    rx: mpsc::UnboundedReceiver<Event>,
    pub seen: Vec<Event>,
    /// Indexes of `seen` that a helper already acted on (see [`lead_accepts_when_waiting`]).
    pub claimed: std::collections::HashSet<usize>,
}

impl Watcher {
    /// Waits for the first event matching `pred`, keeping everything seen.
    ///
    /// The wait is for a fact that lands, not a reason to fail early: it lasts
    /// [`wait_limit`], and hubs running at once are
    /// limited ([`hub_permit`]) so that a loaded machine stays within it.
    pub async fn until(&mut self, what: &str, pred: impl Fn(&Event) -> bool) -> Event {
        let deadline = tokio::time::Instant::now() + wait_limit();
        loop {
            let event = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "timed out waiting for {what}; saw {:#?}\noutput:\n{}",
                        types(&self.seen),
                        self.output()
                    )
                })
                .expect("event stream ended");
            self.seen.push(event.clone());
            if pred(&event) {
                return event;
            }
        }
    }

    /// Like [`Self::until`], but an event already seen counts too.
    pub async fn find(&mut self, what: &str, pred: impl Fn(&Event) -> bool) -> Event {
        if let Some(event) = self.seen.iter().find(|e| pred(e)) {
            return event.clone();
        }
        self.until(what, pred).await
    }

    pub async fn turn_completed(&mut self) -> Event {
        self.until("turn completed", turn_completed).await
    }

    pub async fn output_with(&mut self, needle: &str) -> Event {
        self.until(needle, output_contains(needle)).await
    }

    /// Concatenated `agent.output` text seen so far.
    pub fn output(&self) -> String {
        self.seen
            .iter()
            .filter_map(|e| match &e.kind {
                crossagents_api_types::EventKind::AgentOutput { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

pub fn types(events: &[Event]) -> Vec<&'static str> {
    events.iter().map(|e| e.kind.type_name()).collect()
}

/// Tells the lead `text` once task `key` waits for its acceptance. The lead does not get the
/// worker's report any more: its notice says the task waits, and the lead acts on that. A test
/// that had the lead accept or finish from the report sends the same calls here instead.
///
/// A notice read earlier, while another wait went on, counts too: each notice is acted on once.
pub async fn lead_accepts_when_waiting(
    t: &TestHub,
    w: &mut Watcher,
    lead: impl std::fmt::Display,
    key: &str,
    text: &str,
) {
    let said = format!("#{key} waits for your acceptance");
    let is_it = |e: &Event| matches!(&e.kind, EventKind::NoticeRecorded { line, .. } if line.contains(&said));
    let read = w
        .seen
        .iter()
        .enumerate()
        .find(|(i, e)| !w.claimed.contains(i) && is_it(e))
        .map(|(i, _)| i);
    match read {
        Some(i) => {
            w.claimed.insert(i);
        }
        None => {
            w.until(&said, is_it).await;
            let last = w.seen.len() - 1;
            w.claimed.insert(last);
        }
    }
    t.send(lead, text).await;
}
