//! Glue between the runtime and the orchestrator: per-session agent tokens, mounting the
//! `crossagents mcp` server into solo and owned team sessions, and the [`AgentHost`] the orchestrator
//! uses to manage agents.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use crossagents_core::exec::{AgentExecution, EXECUTABLE_ENV, Executor, RESOURCES_ENV};
use crossagents_core::{
    Agent, AgentId, CoreError, EGRESS_ENV, Envelope, EventBus, EventKind, McpServerSpec, MessageId,
    MessageSource, RunId, SessionDomain,
};
use crossagents_orchestrator::workspace::worktree_env;
use crossagents_core::model::{RouteDecision, RouteMode};
use crossagents_core::notify::ContinuationIntent;
use crossagents_orchestrator::{AgentHost, ContinuationDecision};
use crossagents_plugins::PluginRegistry;

use crate::collab::{TOKEN_ENV, URL_ENV};
use crate::runtime::{Runtime, SessionExtras, SessionSetup};

pub(crate) use super::AgentTokens;

/// Mounts the Hub's browser tools for solo sessions and collaboration tools for owned teams.
pub(crate) struct CollabSetup {
    pub tokens: Arc<AgentTokens>,
    pub accounts: Arc<crate::accounts::Accounts>,
    /// The plugins the hub knows: their descriptions' CLI floors and the drivers that report
    /// a CLI's version.
    pub plugins: PluginRegistry,
    /// Command that runs the MCP server, e.g. `["/path/crossagents", "mcp"]`.
    pub mcp_command: Vec<String>,
    /// The Hub's own executable, independent of the MCP server configuration.
    pub executor: Executor,
    /// Further MCP servers from `[mcp.<name>]`, mounted into every session besides the
    /// collaboration one.
    pub extra_mcp: Vec<McpServerSpec>,
    /// The hub's API base URL, known once the listener is bound.
    pub url: OnceLock<String>,
    /// Root of run and task worktrees: agents working there build into their own target
    /// directory.
    pub worktrees: PathBuf,
    /// The common user-tool directories appended to an agent's `PATH` when they exist
    /// (`workspace::worktree_env`).
    pub tool_dirs: Vec<PathBuf>,
    /// Decides guarded agents' permission requests; set once the orchestrator exists.
    pub orchestrator: Arc<OnceLock<Arc<crossagents_orchestrator::Orchestrator>>>,
}

impl CollabSetup {
    fn execution(&self, agent: &Agent) -> Result<AgentExecution, CoreError> {
        worktree_env(&self.worktrees, &agent.cwd, &self.executor, &self.tool_dirs)
            .map_err(CoreError::Conflict)
    }

    /// The account's environment, plus what the project declares for an agent in a run
    /// worktree; the account's wins.
    async fn agent_env(
        &self,
        agent: &Agent,
        project_env: Vec<(String, String)>,
    ) -> Result<Vec<(String, String)>, CoreError> {
        let account = self.accounts.agent_env(agent).await?;
        let mut env = with_project_env(account, project_env);
        // Agent executors must compete in the same hub lock namespace as acceptance checks.
        if let Some(home) = self.worktrees.parent() {
            env.retain(|(name, _)| !name.eq_ignore_ascii_case(crate::HUB_HOME_ENV));
            env.push((
                crate::HUB_HOME_ENV.into(),
                home.to_string_lossy().into_owned(),
            ));
        }
        // Both open and adoption must compute exactly the same environment. A solo
        // session (or a staged team's capability probe) has no collaboration credentials.
        if self.accounts.store().team_work(agent.id).await?.is_none() {
            env.retain(|(name, _)| {
                !name.eq_ignore_ascii_case(URL_ENV) && !name.eq_ignore_ascii_case(TOKEN_ENV)
            });
            env.push((URL_ENV.into(), String::new()));
            env.push((TOKEN_ENV.into(), String::new()));
        }
        Ok(env)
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
        } else if name.eq_ignore_ascii_case(RESOURCES_ENV) || name.eq_ignore_ascii_case(EXECUTABLE_ENV) {
            // Executor location and resolved resource identities belong to the Hub.
            account.retain(|(key, _)| !key.eq_ignore_ascii_case(&name));
            account.push((name, value));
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
        self.agent_env(agent, self.execution(agent)?.environment).await
    }

    async fn prepare(&self, agent: &Agent) -> Result<SessionExtras, CoreError> {
        // An existing agent does not open a session on a CLI below its description's floor
        // either: the same gate `POST /v1/agents` puts on new ones, for agents made before it
        //. A CLI that has not answered its version starts as
        // before.
        crate::plugins::version_gate::check(agent, &self.plugins).await?;
        self.accounts.verify_session_exit(agent).await?;
        let execution = self.execution(agent)?;
        let execution_guide = execution_guide(&execution)?;
        let agent_env = self.agent_env(agent, execution.environment).await?;
        self.accounts.check_fingerprint(agent, &agent_env).await?;
        let (permission, permissions) = self.permissions(agent).await;
        let store = self.accounts.store();
        let domain = store.session_domain(agent.id).await?;
        let work = if domain == SessionDomain::Team {
            store.team_work(agent.id).await?
        } else {
            None
        };
        if let Some(work) = work
            && store.get_work(work).await?.archived_at.is_some()
        {
            return Err(CoreError::Conflict("restore the work group first".into()));
        }
        let team = work.is_some();
        let mut guide = if team {
            crossagents_orchestrator::agent_guide(self.orchestrator.get().map(Arc::as_ref), agent)
                .await
        } else {
            String::new()
        };
        if !guide.is_empty() {
            guide.push_str("\n\n");
        }
        guide.push_str(&execution_guide);
        let instructions = instructions(agent, &guide);
        let supports_mcp = self
            .plugins
            .driver(&agent.plugin, agent.driver.as_deref())
            .is_ok_and(|resolved| resolved.driver.capabilities().mcp);
        let attach_hub_mcp = supports_mcp && (domain == SessionDomain::Solo || team);
        let Some((program, args)) = attach_hub_mcp
            .then(|| self.mcp_command.split_first())
            .flatten()
        else {
            return Ok(SessionExtras {
                mcp_servers: self.extra_mcp.clone(),
                credential: None,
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
        let claim = store.claim_of(agent.id).await?;
        let token = self.tokens.issue(agent.id, work, claim.as_ref()).await;
        let env = BTreeMap::from([(URL_ENV.to_owned(), url), (TOKEN_ENV.to_owned(), token.clone())]);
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
            credential: Some(token),
            instructions: Some(instructions),
            env: agent_env,
            permission,
            permissions,
        })
    }

    async fn revoke_credential(&self, token: &str) {
        self.tokens.revoke(token).await;
    }

    async fn bind_mcp_session(&self, token: &str, binding: super::McpSessionBinding) {
        self.tokens.bind_mcp_session(token, binding).await;
    }

    async fn revoke_agent_credentials(&self, agent: AgentId) {
        self.tokens.revoke_agent(agent).await;
    }

    async fn adoption_credential(&self, agent: &Agent) -> Result<Option<String>, CoreError> {
        let store = self.accounts.store();
        let domain = store.session_domain(agent.id).await?;
        let work = store.team_work(agent.id).await?;
        if domain == SessionDomain::Team && work.is_none() {
            return Ok(None);
        }
        if self.mcp_command.is_empty() || !self.plugins.driver(&agent.plugin, agent.driver.as_deref())
            .is_ok_and(|resolved| resolved.driver.capabilities().mcp) {
            return Ok(None);
        }
        let claim = store.claim_of(agent.id).await?;
        self.tokens
            .for_agent(agent.id, domain, work, claim.as_ref())
            .await
            .map(Some)
            .ok_or_else(|| {
                CoreError::Conflict(
                    "restart required for a session without its current tool credential".into(),
                )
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
            store: self.accounts.store().clone(),
            instance: std::sync::OnceLock::new(),
            cancelled: tokio::sync::watch::channel(
                crossagents_core::tool_lifecycle::ApprovalCancellationReason::Vendor,
            )
            .0,
            closed: std::sync::Mutex::new(None),
        });
        // During recovery the orchestrator is still being constructed, but the persisted
        // group and run policy are already available.
        let permission = crossagents_orchestrator::approval::effective_permission(
            self.accounts.store().as_ref(),
            agent,
            None,
        )
        .await;
        let handler = (permission == crossagents_core::PermissionPolicy::Guard)
            .then_some(guard as Arc<dyn crossagents_core::PermissionHandler>);
        (Some(permission), handler)
    }
}

/// The exact native argv survives spaces and platform path separators. The agent chooses
/// quoting for the shell its command tool actually uses.
fn execution_guide(execution: &AgentExecution) -> Result<String, CoreError> {
    let prefix = serde_json::to_string(&execution.executor.project_argv())
        .map_err(|e| CoreError::Agent(format!("cannot encode executor argv: {e}")))?;
    let names = match execution.resources.as_deref() {
        None => {
            "No managed worktree execution configuration for this working directory.".to_owned()
        }
        Some([]) => "No project resources are declared for this checkout.".to_owned(),
        Some(resources) => {
            let names = resources
                .iter()
                .map(|r| format!("{} ({})", r.name, r.access.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Declared project resources: {names}.")
        }
    };
    Ok(format!(
        "Execution contract for your working directory. {names}\n\
         Executor argv prefix (JSON): `{prefix}`. Append the command and its arguments as \
         separate argv elements. The executable's absolute path is also supplied as {EXECUTABLE_ENV}. \
         For a shell-only tool, use its actual shell syntax. For example, the executable can \
         be invoked as `\"${EXECUTABLE_ENV}\"` in a POSIX shell, `& $env:{EXECUTABLE_ENV}` in \
         PowerShell, or `\"%{EXECUTABLE_ENV}%\"` in cmd.exe. Follow that with the remaining argv \
         elements, quoting each as needed. The executor acquires the declared resources in their \
         configured modes before running the command."
    ))
}

/// Who the agent is (name, model, card), then how it works with the hub (its role's guide),
/// then the project's rules when its own CLI would not read them.
fn instructions(agent: &Agent, guide: &str) -> String {
    let mut text = format!("{}\n\n{guide}", agent.identity());
    if let Some(section) = crate::runtime::rules::for_agent(agent) {
        text.push_str("\n\n");
        text.push_str(&section);
    }
    text
}

/// The hub as seen by the orchestrator.
pub(crate) struct HubHost {
    pub runtime: Arc<Runtime>,
    pub bus: Arc<EventBus>,
    pub accounts: Arc<crate::accounts::Accounts>,
    pub models: Arc<crate::plugins::models::ModelChoice>,
    /// The hub's home, for files kept per agent (attachments).
    pub home: PathBuf,
}

#[async_trait]
impl AgentHost for HubHost {
    async fn send(
        &self,
        agent: AgentId,
        from: MessageSource,
        text: String,
    ) -> Result<(), CoreError> {
        self.runtime.send(agent, text, from).await.map(|_| ())
    }

    async fn send_envelope(
        &self,
        agent: AgentId,
        envelope: Envelope,
        now: bool,
    ) -> Result<(), CoreError> {
        if now {
            self.runtime.send_now_envelope(agent, envelope).await
        } else {
            self.runtime.send_envelope(agent, envelope).await
        }
        .map(|_| ())
    }

    async fn interrupt(&self, agent: AgentId) -> Result<(), CoreError> {
        match self.runtime.cancel(agent).await {
            Err(CoreError::Conflict(_)) => Ok(()), // not running: nothing to stop
            other => other,
        }
    }

    async fn withdraw(&self, agent: AgentId, message: MessageId) -> Result<(), CoreError> {
        self.runtime.withdraw(agent, message).await
    }

    async fn notify(
        &self,
        agent: AgentId,
        topic: &str,
        line: &str,
        class: crossagents_core::NoticeClass,
    ) -> Result<(), CoreError> {
        self.runtime.notify(agent, topic, line, class).await
    }

    async fn notify_continuation(
        &self,
        intent: ContinuationIntent,
        line: &str,
    ) -> Result<(), CoreError> {
        self.runtime.notify_continuation(intent, line).await
    }

    async fn commit_continuation(
        &self,
        decision: ContinuationDecision<'_>,
    ) -> Result<(), CoreError> {
        self.runtime.commit_continuation(decision).await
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
        let agent = Agent {
            name,
            name_source,
            ..agent
        };
        self.bus.store().insert_team_agent(&agent).await?;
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
        self.runtime.archive(agent, true).await.map(|_| ())
    }

    async fn archive_agent_after_turn(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.archive_after_turn(agent).await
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
        self.runtime.set_model(agent, model, None, None).await
    }

    async fn usage_report(&self, run: Option<RunId>) -> Result<serde_json::Value, CoreError> {
        use crossagents_api_types::UsageGroup;
        let store = self.bus.store().as_ref();
        let mut reports = crate::workspace::usage::compute_for_groups(
            store,
            &[UsageGroup::Run, UsageGroup::Agent],
            &self.home,
        )
        .await?;
        let by_agent = reports
            .pop()
            .ok_or_else(|| CoreError::Storage("missing agent usage".into()))?;
        let by_run = reports
            .pop()
            .ok_or_else(|| CoreError::Storage("missing run usage".into()))?;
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
        self.runtime.stop(agent).await
    }

    async fn place(&self, agent: AgentId, dir: &Path, carry: bool) -> Result<(), CoreError> {
        self.runtime.place(agent, dir, carry).await.map(|_| ())
    }

    async fn begin_segment(
        &self,
        agent: AgentId,
        dir: &Path,
        plan: &crossagents_core::SegmentPlan,
    ) -> Result<(), CoreError> {
        self.runtime
            .begin_segment(agent, dir, plan)
            .await
            .map(|_| ())
    }

    async fn send_home(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.send_home(agent).await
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
        self.runtime.archive(agent, false).await.map(|_| ())
    }

    async fn can_move(&self, agent: &Agent) -> bool {
        self.runtime
            .capabilities(agent)
            .await
            .is_some_and(|c| c.move_cwd)
    }

    async fn renew_session(&self, agent: AgentId) -> Result<bool, CoreError> {
        self.runtime.renew(agent).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_worktree_resolves_its_explicit_configuration_independently() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        let task = root.join("ab12cd34").join("auth");
        let integration = root.join("ab12cd34").join("integration");
        let other = root.join("ff00ee11").join("integration");
        let executor = Executor::new(&dir.path().join("CrossAgents App/crossagents")).unwrap();
        for checkout in [&task, &integration, &other] {
            std::fs::create_dir_all(checkout).unwrap();
            std::fs::write(checkout.join("package.json"), "{}").unwrap();
            std::fs::write(checkout.join("crossagents.toml"), "[run.env]\nOUTPUT_DIR = \"{build}/assets\"\n[resources]\nassets = { path = \"{build}/assets\" }\n").unwrap();
        }
        let execution = |checkout: &Path| worktree_env(&root, checkout, &executor, &[]).unwrap();
        let env = |checkout: &Path| execution(checkout).environment;
        let value = |env: &[(String, String)], name: &str| {
            env.iter().find(|(k, _)| k == name).unwrap().1.clone()
        };
        let task_env = env(&task);
        let target = value(&task_env, "OUTPUT_DIR");
        assert!(Path::new(&target).ends_with(Path::new("ab12cd34").join("targets/auth/assets")));
        let resources: serde_json::Value =
            serde_json::from_str(&value(&task_env, "CROSSAGENTS_RESOURCES")).unwrap();
        assert_eq!(resources[0]["name"], "assets");
        assert_eq!(resources[0]["path"], target);
        let subdir = task.join("src");
        std::fs::create_dir_all(&subdir).unwrap();
        assert_eq!(env(&subdir), task_env);
        let instructions = execution_guide(&execution(&subdir)).unwrap();
        let prefix = serde_json::to_string(&executor.project_argv()).unwrap();
        assert!(instructions.contains(&prefix), "{instructions}");
        assert!(instructions.contains("assets (exclusive)"), "{instructions}");
        assert!(!instructions.contains("--resource build"), "{instructions}");
        assert_eq!(value(&task_env, EXECUTABLE_ENV), executor.program());
        assert_ne!(value(&env(&integration), "OUTPUT_DIR"), target);
        assert_ne!(value(&env(&other), "OUTPUT_DIR"), target);
        for outside in [dir.path(), &root, &root.join("ab12cd34"), Path::new(&target)] {
            assert_eq!(value(&env(outside), RESOURCES_ENV), "[]");
            assert_eq!(value(&env(outside), EXECUTABLE_ENV), executor.program());
            assert!(execution_guide(&execution(outside)).unwrap().contains("No managed worktree"));
        }
        std::fs::remove_file(other.join("crossagents.toml")).unwrap();
        std::fs::write(other.join("Cargo.toml"), "").unwrap();
        assert_eq!(value(&env(&other), RESOURCES_ENV), "[]");
        assert!(execution_guide(&execution(&other)).unwrap().contains("No project resources"));
    }

    #[test]
    fn worktree_path_honors_the_projects_explicit_value() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        let task = root.join("ab12cd34").join("auth");
        let tools = dir.path().join("tools");
        let executor = Executor::new(&dir.path().join("crossagents")).unwrap();
        std::fs::create_dir_all(&task).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        let path = |extra: &[PathBuf]| {
            worktree_env(&root, &task, &executor, extra)
                .unwrap()
                .environment
                .into_iter()
                .find(|(key, _)| key == "PATH")
                .map(|(_, path)| path)
        };
        assert!(path(&[]).is_none());
        let inherited = path(std::slice::from_ref(&tools)).unwrap();
        assert_eq!(
            std::env::split_paths(&inherited).last(),
            Some(tools.clone())
        );
        std::fs::write(
            task.join("crossagents.toml"),
            "[run.env]\nPATH = \"{checkout}/bin\"\n",
        )
        .unwrap();
        assert_eq!(
            Path::new(&path(&[tools]).unwrap()),
            dunce::canonicalize(&task).unwrap().join("bin")
        );
    }

    #[test]
    fn the_accounts_environment_wins_over_the_projects() {
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        let env = with_project_env(
            vec![pair("HTTPS_PROXY", "http://127.0.0.1:7890")],
            vec![
                pair("HTTPS_PROXY", "http://elsewhere"),
                pair("OUTPUT_DIR", "/b"),
            ],
        );
        assert_eq!(
            env,
            [
                pair("HTTPS_PROXY", "http://127.0.0.1:7890"),
                pair("OUTPUT_DIR", "/b")
            ]
        );
    }

    #[test]
    fn executor_contract_wins_over_account_overrides() {
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        let env = with_project_env(
            vec![pair("crossagents_executable", "other"), pair(RESOURCES_ENV, "forged")],
            vec![pair(EXECUTABLE_ENV, "actual"), pair(RESOURCES_ENV, "[]")],
        );
        assert_eq!(env, [pair(EXECUTABLE_ENV, "actual"), pair(RESOURCES_ENV, "[]")]);
    }

    #[test]
    fn a_project_cannot_set_the_hubs_egress_policy() {
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        let env = with_project_env(
            Vec::new(),
            vec![pair(EGRESS_ENV, "allow_direct"), pair("OUTPUT_DIR", "/b")],
        );
        assert_eq!(env, [pair("OUTPUT_DIR", "/b")]);
        // Case does not let it in either, on any platform.
        let env = with_project_env(
            Vec::new(),
            vec![pair("crossagents_egress_policy", "allow_direct")],
        );
        assert!(env.is_empty(), "{env:?}");
    }

    #[tokio::test]
    async fn antigravity_sessions_receive_distinct_collaboration_credentials() {
        use chrono::Utc;
        use crossagents_core::{
            Account, AccountProvider, AccountStatus, AgentStatus, LoginCommand, ModelInfo,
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
            executor: Executor::new(&dir.path().join("CrossAgents App/crossagents")).unwrap(),
            extra_mcp: Vec::new(),
            url: OnceLock::from("http://127.0.0.1:1".to_owned()),
            worktrees: dir.path().join("worktrees"),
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
            home: dir.path().to_path_buf(),
            cwd: dir.path().to_path_buf(),
            config,
            status: AgentStatus::Idle,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            topic: None,
            archived_at: None,
        };

        // Solo and team use the same MCP transport with different Hub permissions.
        let solo = make_agent("solo-agy", "antigravity", serde_json::json!({}));
        store.insert_agent(&solo).await.unwrap();
        let solo_extras = setup.prepare(&solo).await.unwrap();
        assert_eq!(solo_extras.mcp_servers[0].name, "crossagents");
        assert_eq!(setup.adoption_credential(&solo).await.unwrap(), solo_extras.credential);
        assert_eq!(solo_extras.env, setup.environment(&solo).await.unwrap());
        assert!(solo_extras.env.contains(&(EXECUTABLE_ENV.into(), setup.executor.program().into())));
        assert!(solo_extras.instructions.as_ref().unwrap().contains(
            &serde_json::to_string(&setup.executor.project_argv()).unwrap()
        ));
        assert_eq!(solo_extras.mcp_servers[0].command, Path::new("crossagents"));

        // 2. Team Antigravity session (recruited / part of a team) -> attaches `crossagents`.
        //    The driver registers that server in agy's global file and keeps the session
        //    token in the process environment. A different server name is what the driver warns about.
        let team = make_agent(
            "team-agy",
            "antigravity",
            serde_json::json!({ "spawned_by_run": "run-1" }),
        );
        store.insert_team_agent(&team).await.unwrap();
        store.insert_work(&crossagents_core::Work {
            id: crossagents_core::WorkId::new(),
            title: "Team".into(),
            repo: team.cwd.clone(),
            lead: team.id,
            team: vec![],
            team_permission: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            archived_at: None,
        }).await.unwrap();
        let team_extras = setup.prepare(&team).await.unwrap();
        assert_eq!(
            team_extras
                .mcp_servers
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["crossagents"]
        );

        // An additional server does not shadow the collaboration server.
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
            ["crossagents", "custom"]
        );
    }
}
