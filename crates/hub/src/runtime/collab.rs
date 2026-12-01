//! Glue between the runtime and the orchestrator: per-session agent tokens, mounting the
//! `crossagents mcp` server into every session, and the [`AgentHost`] the orchestrator
//! uses to manage agents.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use crossagents_core::{
    Agent, AgentId, AgentKey, CoreError, EGRESS_ENV, Envelope, EventBus, EventKind,
    McpServerSpec, MessageId, MessageSource, RunId,
};
use crossagents_orchestrator::workspace::worktree_env;
use crossagents_orchestrator::{AgentHost, RouteDecision, RouteMode};
use crossagents_plugins::PluginRegistry;
use tokio::sync::RwLock;

use crate::runtime::{Runtime, SessionExtras, SessionSetup};

pub const URL_ENV: &str = "CROSSAGENTS_URL";
pub const TOKEN_ENV: &str = "CROSSAGENTS_AGENT_TOKEN";

/// Tokens identifying agents to the `/v1/me` API. One per live session. Kept in a file
/// when given one: the tools of an agent taken over by the next hub keep their token.
#[derive(Default)]
pub struct AgentTokens {
    by_token: RwLock<HashMap<String, AgentId>>,
    file: Option<PathBuf>,
}

impl AgentTokens {
    /// Tokens kept in `file`, starting with the ones a previous hub left there.
    pub fn load(file: PathBuf) -> Self {
        let by_token = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            by_token: RwLock::new(by_token),
            file: Some(file),
        }
    }

    fn save(&self, map: &HashMap<String, AgentId>) {
        if let Some(file) = &self.file
            && let Err(err) =
                crate::write_private(file, &serde_json::to_string(map).unwrap_or_default())
        {
            tracing::warn!(error = %err, "cannot save agent tokens");
        }
    }

    /// Issues a fresh token for `agent`, revoking its previous one.
    pub async fn issue(&self, agent: AgentId) -> String {
        let token = format!(
            "ca-agent-{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut map = self.by_token.write().await;
        map.retain(|_, id| *id != agent);
        map.insert(token.clone(), agent);
        self.save(&map);
        token
    }

    /// Keeps only the tokens of `agents` (the ones still running).
    pub async fn retain(&self, agents: &std::collections::HashSet<AgentId>) {
        let mut map = self.by_token.write().await;
        map.retain(|_, id| agents.contains(id));
        self.save(&map);
    }

    pub async fn agent(&self, token: &str) -> Option<AgentId> {
        self.by_token.read().await.get(token).copied()
    }
}

/// Mounts the collaboration MCP server into each agent session.
pub struct CollabSetup {
    pub tokens: Arc<AgentTokens>,
    pub accounts: Arc<crate::accounts::Accounts>,
    /// The plugins the hub knows: their descriptions' CLI floors and the drivers that report
    /// a CLI's version.
    pub plugins: PluginRegistry,
    /// Command that runs the MCP server, e.g. `["/path/crossagents", "mcp"]`.
    pub mcp_command: Vec<String>,
    /// Further MCP servers from `[mcp.<name>]`, mounted into every session besides the
    /// collaboration one.
    pub extra_mcp: Vec<McpServerSpec>,
    /// The hub's API base URL, known once the listener is bound.
    pub url: OnceLock<String>,
    /// Root of run and task worktrees: agents working there build into their own target
    /// directory.
    pub worktrees: PathBuf,
    /// `<home>/shims/<version>`, the shims a run worktree's `PATH` starts with
    ///; `None` leaves `PATH` alone.
    pub shims: Option<PathBuf>,
    /// The common user-tool directories appended to an agent's `PATH` when they exist
    /// (`workspace::worktree_env`).
    pub tool_dirs: Vec<PathBuf>,
    /// Decides guarded agents' permission requests; set once the orchestrator exists.
    pub orchestrator: Arc<OnceLock<Arc<crossagents_orchestrator::Orchestrator>>>,
}

impl CollabSetup {
    /// The account's environment, plus what the project declares for an agent in a run
    /// worktree; the account's wins.
    async fn agent_env(&self, agent: &Agent) -> Result<Vec<(String, String)>, CoreError> {
        if crate::runtime::is_remote_agent(agent) {
            // A relay account's endpoint and key go along; a login's home is a path here.
            return Ok(self.accounts.remote_env(agent).await);
        }
        let account = self.accounts.agent_env(agent).await?;
        let env = with_project_env(
            account,
            worktree_env(
                &self.worktrees,
                &agent.cwd,
                self.shims.as_deref(),
                &self.tool_dirs,
            ),
        );
        Ok(env)
    }

    /// Whether `agent` is a standalone solo chat (neither spawned/recruited by a team/run,
    /// nor claimed/leading/participating in a work team or active run).
    async fn is_solo_session(&self, agent: &Agent) -> bool {
        if agent.config.get("spawned_by_run").is_some()
            || agent.config.get("recruited_for").is_some()
        {
            return false;
        }
        let store = self.accounts.store();
        if store.claim_of(agent.id).await.ok().flatten().is_some() {
            return false;
        }
        if let Ok(works) = store.list_works().await
            && works.iter().any(|w| {
                w.team.contains(&agent.id) || (w.lead == agent.id && !w.team.is_empty())
            })
        {
            return false;
        }
        if let Ok(runs) = store.list_runs().await {
            for run in runs {
                if run.status.is_terminal() {
                    continue;
                }
                if run.planner == agent.id
                    || run.config.worker == agent.id
                    || run.config.reviewer == Some(agent.id)
                    || run.config.team.contains(&agent.id)
                {
                    return false;
                }
                if let Ok(tasks) = store.list_tasks(run.id).await
                    && tasks
                        .iter()
                        .any(|t| t.assignee == Some(agent.id) || t.reviewer == Some(agent.id))
                {
                    return false;
                }
            }
        }
        true
    }
}

/// `account` plus each of `project` it does not set itself (names compared as the platform
/// does).
///
/// `CROSSAGENTS_EGRESS_POLICY` is hub-owned: a project must not be able to push an unbound
/// session onto a bare-IP direct connection, so a project entry for it is dropped rather
/// than merged.
fn with_project_env(
    mut account: Vec<(String, String)>,
    project: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let same = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let is_proxy_override = |key: &str| {
        crossagents_drivers::process::is_proxy_env_key(key) || key.eq_ignore_ascii_case("NO_PROXY")
    };
    let account_sets_proxy = account.iter().any(|(n, _)| is_proxy_override(n));
    for (name, value) in project {
        // In any case on every platform: a child on Windows reads it case-insensitively, and
        // a differently cased name must not slip past the hub's own value anywhere.
        if name.eq_ignore_ascii_case(EGRESS_ENV) {
            tracing::warn!(%name, "the hub sets it; the project's value is not used");
        } else if is_proxy_override(&name) && account_sets_proxy {
            tracing::warn!(%name, "the account/hub sets proxy; the project's value is not used");
        } else if account.iter().any(|(n, _)| same(n, &name)) {
            tracing::warn!(%name, "the account sets it; the project's value is not used");
        } else {
            account.push((name, value));
        }
    }
    account
}

#[async_trait]
impl SessionSetup for CollabSetup {
    async fn environment(&self, agent: &Agent) -> Result<Vec<(String, String)>, CoreError> {
        self.agent_env(agent).await
    }

    async fn prepare(&self, agent: &Agent) -> Result<SessionExtras, CoreError> {
        let remote = crate::runtime::is_remote_agent(agent);
        let agent_env = if remote {
            // Remote nodes run their own local CLIs, logins, proxies and filesystem; only a
            // relay account's endpoint and key come from here.
            self.accounts.remote_env(agent).await
        } else {
            // An existing agent does not open a session on a CLI below its description's floor
            // either: the same gate `POST /v1/agents` puts on new ones, for agents made before it
            //. A CLI that has not answered its version starts as
            // before.
            crate::plugins::version_gate::check(agent, &self.plugins).await?;
            self.accounts.verify_session_exit(agent).await?;
            let agent_env = self.agent_env(agent).await?;
            self.accounts.check_fingerprint(agent, &agent_env).await?;
            agent_env
        };
        let (permission, permissions) = self.permissions(agent).await;
        let groups = match self.orchestrator.get() {
            Some(orchestrator) => orchestrator.groups(agent).await,
            None => crossagents_orchestrator::messaging::groups_of(agent, None),
        };
        let instructions = instructions(agent, &groups);
        let supports_mcp = self
            .plugins
            .driver(&agent.plugin, agent.driver.as_deref())
            .is_ok_and(|resolved| resolved.driver.capabilities().mcp);
        let attach_collab_mcp = supports_mcp || !self.is_solo_session(agent).await;
        let Some((program, args)) = attach_collab_mcp
            .then(|| self.mcp_command.split_first())
            .flatten()
        else {
            return Ok(SessionExtras {
                mcp_servers: self.extra_mcp.clone(),
                instructions: Some(instructions),
                env: agent_env,
                permission,
                permissions,
            });
        };
        let url = self
            .url
            .get()
            .cloned()
            .ok_or_else(|| CoreError::Agent("hub URL not known yet".into()))?;
        let token = self.tokens.issue(agent.id).await;
        let env = BTreeMap::from([(URL_ENV.to_owned(), url), (TOKEN_ENV.to_owned(), token)]);
        let mut mcp_servers = vec![McpServerSpec {
            name: "crossagents".into(),
            command: PathBuf::from(program),
            args: args.to_vec(),
            env,
        }];
        // The hub's own tools come first: an `[mcp.<name>]` entry cannot shadow them.
        mcp_servers.extend(self.extra_mcp.iter().cloned());
        Ok(SessionExtras {
            mcp_servers,
            instructions: Some(instructions),
            env: agent_env,
            permission,
            permissions,
        })
    }

    async fn context_windows(
        &self,
        agent: &Agent,
    ) -> (Option<String>, std::collections::HashMap<String, u64>) {
        let account = self.accounts.account_for(agent).await;
        let windows = self
            .accounts
            .store()
            .context_windows(&agent.plugin, account.as_deref().unwrap_or(""))
            .await
            .unwrap_or_default();
        (account, windows)
    }

    async fn permissions(
        &self,
        agent: &Agent,
    ) -> (
        Option<crossagents_core::PermissionPolicy>,
        Option<Arc<dyn crossagents_core::PermissionHandler>>,
    ) {
        let guard = Arc::new(crate::transport::guard::Guard {
            orchestrator: self.orchestrator.clone(),
            agent: agent.clone(),
        });
        // Before the orchestrator exists (sessions taken over at startup) the policy cannot
        // be told yet; the guard itself checks once it asks.
        let Some(orchestrator) = self.orchestrator.get() else {
            return (None, Some(guard));
        };
        if !orchestrator.guards(agent).await {
            return (None, None);
        }
        (Some(crossagents_core::PermissionPolicy::Guard), Some(guard))
    }
}

/// Who the agent is (name, model, card), then how it works with the hub (its role's guide),
/// then the project's rules when its own CLI would not read them.
fn instructions(
    agent: &Agent,
    groups: &[crossagents_orchestrator::messaging::Group],
) -> String {
    let guide = crossagents_orchestrator::protocol::guide_for(agent, groups);
    let mut text = format!("{}\n\n{guide}", agent.identity());
    let local_rules = (!crate::runtime::is_remote_agent(agent))
        .then(|| crate::runtime::rules::for_agent(agent))
        .flatten();
    if let Some(section) = local_rules.as_deref() {
        text.push_str("\n\n");
        text.push_str(section);
    }
    text
}

/// The hub as seen by the orchestrator.
pub struct HubHost {
    pub runtime: Arc<Runtime>,
    pub bus: Arc<EventBus>,
    pub accounts: Arc<crate::accounts::Accounts>,
    pub models: Arc<crate::plugins::models::ModelChoice>,
    /// The hub's home, for files kept per agent (attachments).
    pub home: PathBuf,
}

#[async_trait]
impl AgentHost for HubHost {
    async fn tell_later(&self, agent: AgentId, topic: &str, line: &str) -> Result<(), CoreError> {
        self.bus.store().get_agent(&AgentKey::Id(agent)).await?;
        self.runtime.tell_later(agent, topic, line.to_owned()).await;
        Ok(())
    }
    async fn send(
        &self,
        agent: AgentId,
        from: MessageSource,
        text: String,
    ) -> Result<(), CoreError> {
        self.runtime
            .send(&AgentKey::Id(agent), text, from)
            .await
            .map(|_| ())
    }

    async fn send_envelope(
        &self,
        agent: AgentId,
        envelope: Envelope,
        now: bool,
    ) -> Result<(), CoreError> {
        let key = AgentKey::Id(agent);
        if now {
            self.runtime.send_now_envelope(&key, envelope).await
        } else {
            self.runtime.send_envelope(&key, envelope).await
        }
        .map(|_| ())
    }

    async fn interrupt(&self, agent: AgentId) -> Result<(), CoreError> {
        match self.runtime.cancel(&AgentKey::Id(agent)).await {
            Err(CoreError::Conflict(_)) => Ok(()), // not running: nothing to stop
            other => other,
        }
    }

    async fn withdraw(&self, agent: AgentId, message: MessageId) -> Result<(), CoreError> {
        self.runtime.withdraw(&AgentKey::Id(agent), message).await
    }

    async fn notify(
        &self,
        agent: AgentId,
        topic: &str,
        line: &str,
        class: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError> {
        self.runtime
            .notify(&AgentKey::Id(agent), topic, line, class)
            .await
    }

    async fn route(
        &self,
        template: AgentId,
        team: &[AgentId],
        limited: Option<AgentId>,
        mode: RouteMode,
    ) -> RouteDecision {
        crate::runtime::routing::route(self, template, team, limited, mode)
            .await
            .unwrap_or_default()
    }

    async fn spawn_agent(&self, agent: Agent) -> Result<Agent, CoreError> {
        if !self.runtime.plugins().contains(&agent.plugin) {
            return Err(CoreError::Conflict(format!(
                "unknown plugin {:?} (available: {})",
                agent.plugin,
                self.runtime.plugins().names().join(", ")
            )));
        }
        let (name, name_source) = crate::transport::identity::free_name(
            self.bus.store().as_ref(),
            Some(agent.name.as_str()),
            true,
            &self.denied_name_words(),
        )
        .await?;
        let profile = agent.profile.normalized()?;
        let agent = Agent {
            profile,
            name,
            name_source,
            ..agent
        };
        self.bus.store().insert_agent(&agent).await?;
        self.bus
            .publish(EventKind::AgentCreated {
                agent: agent.clone(),
            })
            .await?;
        Ok(agent)
    }

    async fn available_models(&self, plugin: &str) -> Result<Vec<String>, CoreError> {
        let Some(driver) = self
            .runtime
            .plugins()
            .defaults()
            .into_iter()
            .find(|d| d.name() == plugin)
        else {
            return Ok(Vec::new());
        };
        if !driver.installed() {
            return Ok(Vec::new());
        }
        // A plugin without accounts (an ACP agent) runs whatever it lists.
        if !self.accounts.manages(plugin) {
            return Ok(self
                .models
                .filter_with_defaults(plugin, driver.models(), &HashSet::new()));
        }
        let accounts: Vec<_> = self
            .bus
            .store()
            .list_accounts()
            .await?
            .into_iter()
            .filter(|a| a.provider == plugin)
            .collect();
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        let mut models = Vec::new();
        let mut manual = HashSet::new();
        for account in &accounts {
            if let Some(api) = &account.api {
                manual.extend(
                    api.models
                        .iter()
                        .map(|m| m.trim().to_owned())
                        .filter(|m| !m.is_empty()),
                );
            }
            if let Ok(list) = self.accounts.models(&account.id).await {
                models.extend(list.into_iter().map(|m| m.id));
            }
        }
        // An account that has not reported its models yet: the plugin's own list.
        if models.is_empty() {
            models = driver.models();
        }
        models.sort();
        models.dedup();
        Ok(self.models.filter_with_defaults(plugin, models, &manual))
    }

    async fn archive_agent(&self, agent: AgentId) -> Result<(), CoreError> {
        self.runtime
            .archive(&AgentKey::Id(agent), true)
            .await
            .map(|_| ())
    }

    async fn archive_agent_after_turn(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.archive_after_turn(&AgentKey::Id(agent)).await
    }

    fn plugin_names(&self) -> Vec<String> {
        self.runtime
            .plugins()
            .defaults()
            .into_iter()
            .map(|d| d.name().to_owned())
            .collect()
    }

    fn denied_name_words(&self) -> Vec<String> {
        crate::transport::identity::denied_words(self.runtime.plugins())
    }

    async fn set_model(&self, agent: AgentId, model: Option<String>) -> Result<Agent, CoreError> {
        self.runtime
            .set_model(&AgentKey::Id(agent), model, None, None)
            .await
    }

    async fn usage_report(&self, run: Option<RunId>) -> Result<serde_json::Value, CoreError> {
        use crossagents_api_types::UsageGroup;
        let store = self.bus.store().as_ref();
        let by_run = crate::workspace::usage::compute(store, UsageGroup::Run, &self.home).await?;
        let by_agent = crate::workspace::usage::compute(store, UsageGroup::Agent, &self.home).await?;
        let spent = match run {
            Some(run) => {
                serde_json::to_value(by_run.rows.iter().find(|r| r.key == run.to_string()))
                    .unwrap_or_default()
            }
            None => serde_json::json!({
                "total_cost_usd": by_run.total_cost_usd,
                "estimated_cost_usd": by_run.rows.iter().try_fold(0.0, |sum, row| row.estimated_cost_usd.map(|cost| sum + cost)),
            }),
        };
        let mut quota = Vec::new();
        for account in store.list_accounts().await? {
            if let Ok(status) = self.accounts.status(&account.id).await {
                quota.push(serde_json::json!({
                    "account": account.id,
                    "plan": status.plan,
                    "windows": status.rate_limits,
                    "limit_reached": status.limit_reached,
                    "credits": status.credits,
                }));
            }
        }
        Ok(serde_json::json!({
            "run": run,
            "spent": spent,
            "by_agent": by_agent.rows,
            "accounts": quota,
            "note": "Reported costs and price-table estimates are separate; estimates are unknown without prices.",
        }))
    }

    async fn stop_agent(&self, agent: AgentId) -> Result<(), CoreError> {
        self.runtime.stop(&AgentKey::Id(agent)).await
    }

    async fn place(&self, agent: AgentId, dir: &Path, carry: bool) -> Result<(), CoreError> {
        self.runtime
            .place(&AgentKey::Id(agent), dir, carry)
            .await
            .map(|_| ())
    }

    async fn begin_segment(
        &self,
        agent: AgentId,
        dir: &Path,
        plan: &crossagents_core::SegmentPlan,
    ) -> Result<(), CoreError> {
        self.runtime
            .begin_segment(&AgentKey::Id(agent), dir, plan)
            .await
            .map(|_| ())
    }

    async fn send_home(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.send_home(&AgentKey::Id(agent)).await
    }

    async fn is_busy(&self, agent: AgentId) -> bool {
        self.runtime.is_busy(agent).await
    }

    async fn has_queued(&self, agent: AgentId) -> bool {
        self.runtime.has_queued(agent).await
    }

    async fn serving_person(&self, agent: AgentId) -> bool {
        self.runtime.serving_person(agent).await
    }

    async fn restore_agent(&self, agent: AgentId) -> Result<(), CoreError> {
        self.runtime
            .archive(&AgentKey::Id(agent), false)
            .await
            .map(|_| ())
    }

    async fn can_move(&self, agent: &Agent) -> bool {
        self.runtime
            .capabilities(agent)
            .await
            .is_some_and(|c| c.move_cwd)
    }

    async fn renew_session(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.renew(&AgentKey::Id(agent)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_worktree_of_a_run_builds_apart_and_checks_build_with_its_worker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        let task = root.join("ab12cd34").join("auth");
        let integration = root.join("ab12cd34").join("integration");
        let other = root.join("ff00ee11").join("integration");
        for d in [&task, &integration, &other] {
            std::fs::create_dir_all(d).unwrap();
            // Rust projects: the preset sets the build directory.
            std::fs::write(d.join("Cargo.toml"), "").unwrap();
        }
        let env = worktree_env(&root, &task, None, &[]);
        let target_var = |env: Vec<(String, String)>| {
            env.iter()
                .find(|(name, _)| name == "CARGO_TARGET_DIR")
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| panic!("{env:?}"))
        };
        let value = target_var(env.clone());
        let target = PathBuf::from(&value);
        assert!(target.is_absolute());
        // Its own directory, under its run and its tree, never the run's or a sibling's.
        assert!(
            target.ends_with(
                Path::new("ab12cd34")
                    .join("targets")
                    .join("auth")
                    .join("cargo")
            ),
            "{value}"
        );
        // The agent holds the same build directory the preset injects into it.
        let (name, json) = env
            .iter()
            .find(|(name, _)| name == "CROSSAGENTS_RESOURCES")
            .unwrap_or_else(|| panic!("{env:?}"));
        assert_eq!(name, "CROSSAGENTS_RESOURCES");
        let resources: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(resources[0]["name"], "build");
        assert_eq!(resources[0]["path"], value.as_str());

        assert_ne!(
            target_var(worktree_env(&root, &integration, None, &[])),
            value
        );
        assert_ne!(target_var(worktree_env(&root, &other, None, &[])), value);
        // Chats in a person's checkout, the root itself, the run's directory and the build
        // directories keep the inherited setting.
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        assert!(worktree_env(&root, dir.path(), None, &[]).is_empty());
        assert!(worktree_env(&root, &root, None, &[]).is_empty());
        assert!(worktree_env(&root, &root.join("ab12cd34"), None, &[]).is_empty());
        assert!(worktree_env(&root, &target, None, &[]).is_empty());
        // A project that is not Rust gets no cargo setting.
        std::fs::remove_file(other.join("Cargo.toml")).unwrap();
        std::fs::write(other.join("package.json"), "{}").unwrap();
        assert!(worktree_env(&root, &other, None, &[]).is_empty());
    }

    #[test]
    fn a_run_worktree_puts_the_shims_in_front_of_path_unless_it_shims_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        let task = root.join("ab12cd34").join("auth");
        std::fs::create_dir_all(&task).unwrap();
        std::fs::write(task.join("Cargo.toml"), "").unwrap();
        let shims = dir.path().join("shims").join("1.0.0");
        std::fs::create_dir_all(&shims).unwrap();
        let path_of = |env: Vec<(String, String)>| {
            env.into_iter()
                .find(|(name, _)| name == "PATH")
                .map(|(_, value)| value)
        };
        // Each directory of the original PATH once: the worktree's PATH drops repeats.
        let mut original: Vec<PathBuf> = Vec::new();
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            if !original.contains(&dir) {
                original.push(dir);
            }
        }

        // Rust: `cargo` in the worktree comes from the shim directory, and the rest of PATH
        // is the original value.
        let path = path_of(worktree_env(&root, &task, Some(&shims), &[])).expect("a PATH");
        let entries: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(entries, [vec![shims.clone()], original].concat());

        // `[run] shims = []`: the shim directory is not added at all.
        std::fs::write(task.join("crossagents.toml"), "[run]\nshims = []\n").unwrap();
        assert!(path_of(worktree_env(&root, &task, Some(&shims), &[])).is_none());

        // A hub that could not install the shims leaves PATH alone as well.
        std::fs::remove_file(task.join("crossagents.toml")).unwrap();
        assert!(path_of(worktree_env(&root, &task, None, &[])).is_none());

        // The hub's common tool directories go to the end of the PATH, when they exist.
        let tools = dir.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let path = path_of(worktree_env(
            &root,
            &task,
            None,
            std::slice::from_ref(&tools),
        ))
        .expect("a PATH");
        let entries: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(entries.last(), Some(&tools));
    }

    #[test]
    fn the_accounts_environment_wins_over_the_projects() {
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        let env = with_project_env(
            vec![pair("HTTPS_PROXY", "http://127.0.0.1:7890")],
            vec![
                pair("HTTPS_PROXY", "http://elsewhere"),
                pair("CARGO_TARGET_DIR", "/b"),
            ],
        );
        assert_eq!(
            env,
            [
                pair("HTTPS_PROXY", "http://127.0.0.1:7890"),
                pair("CARGO_TARGET_DIR", "/b")
            ]
        );
    }

    #[test]
    fn a_project_cannot_set_the_hubs_egress_policy() {
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        let env = with_project_env(
            Vec::new(),
            vec![
                pair(EGRESS_ENV, "allow_direct"),
                pair("CARGO_TARGET_DIR", "/b"),
            ],
        );
        assert_eq!(env, [pair("CARGO_TARGET_DIR", "/b")]);
        // Case does not let it in either, on any platform.
        let env = with_project_env(
            Vec::new(),
            vec![pair("crossagents_egress_policy", "allow_direct")],
        );
        assert!(env.is_empty(), "{env:?}");
    }

    #[tokio::test]
    async fn solo_antigravity_skips_collab_mcp_while_team_or_extra_mcp_keeps_it() {
        use chrono::Utc;
        use crossagents_core::{
            Account, AccountProvider, AccountStatus, AgentStatus, LoginCommand, ModelInfo, Role,
            SessionUsage, Store,
        };
        use crossagents_store_sqlite::SqliteStore;

        struct MockAgyProvider;
        #[async_trait]
        impl AccountProvider for MockAgyProvider {
            fn name(&self) -> &str {
                "antigravity"
            }
            fn multi_account(&self) -> bool {
                false
            }
            fn default_home(&self) -> Option<PathBuf> {
                None
            }
            async fn status(&self, _: &Account) -> AccountStatus {
                AccountStatus {
                    logged_in: true,
                    auth_mode: None,
                    email: None,
                    plan: None,
                    subscription_until: None,
                    rate_limits: Vec::new(),
                    limit_reached: false,
                    credits: None,
                    limits: Vec::new(),
                    reset_credits: Vec::new(),
                    source: None,
                    as_of: None,
                    note: None,
                    login_unknown: false,
                }
            }
            async fn sessions(&self, _: &Account) -> Result<Vec<SessionUsage>, CoreError> {
                Ok(Vec::new())
            }
            async fn models(&self, _: &Account) -> Vec<ModelInfo> {
                Vec::new()
            }
            fn login_command(&self, _: &Account) -> LoginCommand {
                unreachable!()
            }
            fn agent_env(&self, _: &Account) -> Vec<(String, String)> {
                Vec::new()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().await.unwrap());
        let bus = Arc::new(EventBus::new(store.clone()));
        let agy_home = dir.path().join("agy-home");
        std::fs::create_dir_all(&agy_home).unwrap();
        store
            .insert_account(&Account {
                id: "antigravity".into(),
                provider: "antigravity".into(),
                label: "本机登录".into(),
                home: agy_home,
                api: None,
                egress: None,
                proxy: None,
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        let accounts = Arc::new(crate::accounts::Accounts::new(
            bus.clone(),
            vec![Arc::new(MockAgyProvider)],
            dir.path().join("accounts"),
        ));
        let setup = CollabSetup {
            tokens: Arc::new(AgentTokens::default()),
            accounts,
            plugins: PluginRegistry::with_config(&BTreeMap::new()),
            mcp_command: vec!["crossagents".into(), "mcp".into()],
            extra_mcp: Vec::new(),
            url: OnceLock::from("http://127.0.0.1:1".to_owned()),
            worktrees: dir.path().join("worktrees"),
            shims: None,
            tool_dirs: Vec::new(),
            orchestrator: Arc::new(OnceLock::new()),
        };

        let make_agent = |name: &str, plugin: &str, config: serde_json::Value| Agent {
            id: AgentId::new(),
            name: name.into(),
            name_source: Default::default(),
            plugin: plugin.into(),
            driver: None,
            model: None,
            role: Role::Worker,
            home: dir.path().to_path_buf(),
            cwd: dir.path().to_path_buf(),
            config,
            status: AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            profile: Default::default(),
            topic: None,
            archived_at: None,
            node: None,
        };

        // 1. Solo Antigravity chat -> no ephemeral `crossagents` MCP server attached.
        let solo = make_agent("solo-agy", "antigravity", serde_json::json!({}));
        store.insert_agent(&solo).await.unwrap();
        let solo_extras = setup.prepare(&solo).await.unwrap();
        assert!(solo_extras.mcp_servers.is_empty(), "{:?}", solo_extras.mcp_servers);

        // 2. Team Antigravity session (recruited / part of a team) -> attaches `crossagents` MCP
        //    so the driver emits the clear Chinese limitation warning.
        let team = make_agent(
            "team-agy",
            "antigravity",
            serde_json::json!({ "spawned_by_run": "run-1" }),
        );
        store.insert_agent(&team).await.unwrap();
        let team_extras = setup.prepare(&team).await.unwrap();
        assert_eq!(
            team_extras
                .mcp_servers
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["crossagents"]
        );

        // 3. Solo Antigravity chat with `[mcp.*]` extra_mcp configured -> keeps `extra_mcp`
        //    (so user sees why per-session `[mcp.*]` cannot be mounted) without `crossagents`.
        let mut setup_with_extra = setup;
        setup_with_extra.extra_mcp = vec![McpServerSpec {
            name: "custom".into(),
            command: PathBuf::from("custom-mcp"),
            args: Vec::new(),
            env: BTreeMap::new(),
        }];
        let solo_extra_extras = setup_with_extra.prepare(&solo).await.unwrap();
        assert_eq!(
            solo_extra_extras
                .mcp_servers
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["custom"]
        );
    }
}
