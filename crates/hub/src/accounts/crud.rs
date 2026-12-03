use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use crossagents_api_types::{
    CreateAccountApi, CreateAccountRequest, UpdateAccountApi, UpdateAccountRequest,
};
use crossagents_core::{
    Account, AccountApi, AccountProvider, Agent, AgentId, AgentStatus, CoreError, EventKind,
    MACHINE_LOGIN_LABEL, RunId, Store, validate_slug,
};

use super::{Accounts, PREFERRED_READ_WAIT, account_of, capitalize, migrate_map_key, same_path};

impl Accounts {
    /// Registers each machine-login vendor's own login (Antigravity, Cursor, CodeBuddy) as
    /// its one account, if it is logged in and no account uses that home yet (label
    /// 「本机登录」). Claude, Codex and Qoder are not registered from their CLI's own
    /// directory: their accounts are CrossAgents' own.
    pub(crate) async fn detect_defaults(&self) -> Result<(), CoreError> {
        use futures::{StreamExt, stream::FuturesUnordered};
        let mut existing = self.store().list_accounts().await?;
        let mut probes = FuturesUnordered::new();
        for (name, provider) in &self.providers {
            if provider.multi_account() {
                continue;
            }
            let Some(home) = provider.default_home() else {
                continue;
            };
            if existing.iter().any(|a| same_path(&a.home, &home)) {
                continue;
            }
            let probe = Account {
                api: None,
                egress: None,
                proxy: None,
                id: name.clone(),
                provider: name.clone(),
                label: String::new(),
                home: home.clone(),
                created_at: Utc::now(),
            };
            let probe_effective = self.with_effective_proxy(&probe);
            probes.push(async move {
                (name, provider.status(&probe_effective).await.logged_in, probe)
            });
        }
        // Register each login as soon as it answers. An unrelated slow quota/status
        // provider must not delay discovering another provider's accounts or models.
        while let Some((name, logged_in, probe)) = probes.next().await {
            if !logged_in || existing.iter().any(|a| same_path(&a.home, &probe.home)) {
                continue;
            }
            let id = if existing.iter().any(|a| a.id == *name) {
                format!("{name}-local")
            } else {
                name.clone()
            };
            let account = Account {
                id,
                label: MACHINE_LOGIN_LABEL.to_owned(),
                ..probe
            };
            self.store().insert_account(&account).await?;
            existing.push(account.clone());
            self.bus
                .publish(EventKind::AccountCreated { account })
                .await?;
        }
        Ok(())
    }

    /// Whether the hub may hold more than one account of `plugin`: `false` for a vendor that
    /// only has the machine's own login, and for a plugin without accounts.
    pub(crate) fn multi_account(&self, plugin: &str) -> bool {
        self.providers.get(plugin).is_some_and(|p| p.multi_account())
    }

    /// The one account of a machine-login vendor: the one on the CLI's own directory.
    async fn machine_login_id(&self, plugin: &str) -> Option<String> {
        let home = self.providers.get(plugin)?.default_home()?;
        self.store()
            .list_accounts()
            .await
            .ok()?
            .into_iter()
            .find(|a| a.provider == plugin && same_path(&a.home, &home))
            .map(|a| a.id)
    }

    /// Drops what the hub cached about an account.
    pub(super) fn forget_account_state(&self, id: &str) {
        crate::lock_unpoisoned(&self.statuses).remove(id);
        self.clear_model_reads(id);
        crate::lock_unpoisoned(&self.observed).remove(id);
        crate::lock_unpoisoned(&self.refresh_attempts).remove(id);
        crate::lock_unpoisoned(&self.default_models).remove(id);
        crate::lock_unpoisoned(&self.egress_blocks).remove(id);
    }

    /// The account an agent runs on: the one it names, else its provider's preferred one
    /// ([`Self::preferred_account_id`]). A vendor that only has the machine's login has just
    /// that account, whatever the agent names.
    /// `None` for a plugin that has no accounts (a custom ACP agent) or a provider with none
    /// yet.
    pub(crate) async fn account_for(&self, agent: &Agent) -> Option<String> {
        if self
            .providers
            .get(&agent.plugin)
            .is_some_and(|p| !p.multi_account())
        {
            return self.machine_login_id(&agent.plugin).await;
        }
        if let Some(id) = account_of(agent) {
            return Some(id);
        }
        self.preferred_account_id(&agent.plugin).await
    }

    /// The account of `plugin` an agent without one of its own runs on: a logged-in one first
    /// (one that has not been read yet is read now), one that is not paused for risk before
    /// one that is; else the first of them. `None` when the provider has no account.
    pub(crate) async fn preferred_account_id(&self, plugin: &str) -> Option<String> {
        if !self.providers.get(plugin)?.multi_account() {
            return self.machine_login_id(plugin).await;
        }
        let matching: Vec<Account> = self
            .store()
            .list_accounts()
            .await
            .ok()?
            .into_iter()
            .filter(|a| a.provider == plugin)
            .collect();
        let mut logged_in = Vec::new();
        for account in &matching {
            let cached = crate::lock_unpoisoned(&self.statuses)
                .get(&account.id)
                .map(|(_, status)| status.logged_in);
            let signed = match cached {
                Some(signed) => signed,
                // Not read yet: read now, but not for longer than a start may wait.
                None => tokio::time::timeout(PREFERRED_READ_WAIT, self.status(&account.id))
                    .await
                    .is_ok_and(|read| read.is_ok_and(|status| status.logged_in)),
            };
            if signed {
                logged_in.push(account);
            }
        }
        let calm = |a: &&Account| !self.is_at_risk(&a.id);
        logged_in
            .iter()
            .copied()
            .find(calm)
            .or_else(|| logged_in.first().copied())
            .or_else(|| matching.iter().find(calm))
            .or_else(|| matching.first())
            .map(|a| a.id.clone())
    }

    pub(crate) async fn create(&self, req: CreateAccountRequest) -> Result<Account, CoreError> {
        let _creating = self.creating.lock().await;
        validate_slug(&req.id)?;
        let provider = self.provider(&req.provider)?.clone();
        if req.api.is_some() && !matches!(req.provider.as_str(), "claude" | "codex") {
            return Err(CoreError::Conflict(
                "中转账号只支持 Claude 和 Codex".into(),
            ));
        }
        // A vendor that only has the machine's login has that one account: a second one is
        // refused, and the first is the machine login itself, not a home of its own.
        let machine_login = !provider.multi_account();
        let home = if machine_login {
            let vendor = capitalize(&req.provider);
            let taken = self
                .store()
                .list_accounts()
                .await?
                .iter()
                .any(|a| a.provider == req.provider);
            let Some(default_home) = provider.default_home() else {
                return Err(CoreError::Conflict(
                    crossagents_core::machine_login_only_message(&vendor),
                ));
            };
            if taken || req.home.is_some() || req.api.is_some() {
                return Err(CoreError::Conflict(
                    crossagents_core::machine_login_only_message(&vendor),
                ));
            }
            default_home
        } else {
            match req.home {
                Some(home) => PathBuf::from(home),
                None => self.root.join(&req.id),
            }
        };
        // Every Claude, Codex and Qoder account has a home of CrossAgents' own: the CLI's
        // directory in the person's profile is never one's, whether it is named here or
        // reached by a link.
        if !machine_login
            && provider
                .user_homes()
                .iter()
                .any(|own| same_path(own, &home))
        {
            return Err(CoreError::Conflict(format!(
                "不能把 {} 自己的目录（{}）用作账号目录：账号只用 CrossAgents 自己的目录",
                capitalize(&req.provider),
                home.display()
            )));
        }
        let api = match &req.api {
            Some(api) => Some(validated_api(api)?),
            None => None,
        };
        if !machine_login {
            let home_dir = home.clone();
            tokio::task::spawn_blocking(move || std::fs::create_dir_all(&home_dir))
                .await
                .map_err(|e| CoreError::Storage(format!("cannot create {}: {e}", home.display())))?
                .map_err(|e| CoreError::Storage(format!("cannot create {}: {e}", home.display())))?;
        }
        let account = Account {
            api: api.as_ref().map(|(api, _)| api.clone()),
            egress: None,
            proxy: None,
            label: req.label.unwrap_or_else(|| {
                if machine_login {
                    MACHINE_LOGIN_LABEL.to_owned()
                } else {
                    req.id.clone()
                }
            }),
            id: req.id,
            provider: req.provider,
            home,
            created_at: Utc::now(),
        };
        if let Some((_, key)) = &api {
            let home_dir = account.home.clone();
            let key = key.clone();
            tokio::task::spawn_blocking(move || crossagents_core::write_api_key(&home_dir, &key))
                .await
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?;
        }
        if let Err(err) = self.store().insert_account(&account).await {
            if account.api.is_some() {
                let home_dir = account.home.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    crossagents_core::remove_api_key(&home_dir)
                })
                .await;
            }
            return Err(err);
        }
        self.forget_account_state(&account.id);
        self.bus
            .publish(EventKind::AccountCreated {
                account: account.clone(),
            })
            .await?;
        self.spawn_account_probe(account.clone(), provider);
        Ok(account)
    }

    /// Edits an account's display label and/or renames its id atomically, and for a relay
    /// account its endpoint, key and model list. A key that is left out stays as it is.
    pub(crate) async fn update(&self, id: &str, req: UpdateAccountRequest) -> Result<Account, CoreError> {
        let _creating = self.creating.lock().await;
        let current = self.store().get_account(id).await?;
        let new_id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&current.id)
            .to_owned();
        let new_label = req
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&current.label)
            .to_owned();
        // Checked before anything changes; the key is stored only after all validations pass.
        let (api, new_key) = match &req.api {
            Some(change) => {
                let (api, key) = updated_api(&current, change)?;
                (Some(api), key)
            }
            None => (current.api.clone(), None),
        };
        let renaming = new_id != current.id;
        let managed_old = self.root.join(id);
        let rename_target = if renaming {
            validate_slug(&new_id)?;
            if self.logins.lock().await.contains_key(id) {
                return Err(CoreError::Conflict(
                    "该账号正在登录中，请先完成登录再修改账号 ID".into(),
                ));
            }
            for agent in self.store().list_agents().await? {
                if agent.status == AgentStatus::Running
                    && self.account_for(&agent).await.as_deref() == Some(id)
                {
                    return Err(CoreError::Conflict(format!(
                        "账号正被运行中的会话「{}」使用，请先停止该会话再修改账号 ID",
                        agent.name
                    )));
                }
            }
            if self.store().get_account(&new_id).await.is_ok() {
                return Err(CoreError::Conflict(format!("账号 ID {new_id:?} 已存在")));
            }
            if same_path(&current.home, &managed_old) {
                let new_home = self.root.join(&new_id);
                let check_home = new_home.clone();
                let exists = tokio::task::spawn_blocking(move || check_home.exists())
                    .await
                    .map_err(|e| CoreError::Storage(format!("检查账号目录失败：{e}")))?;
                if exists {
                    return Err(CoreError::Conflict(format!(
                        "目标账号目录已存在：{}",
                        new_home.display()
                    )));
                }
                Some(new_home)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(key) = &new_key {
            let home_dir = current.home.clone();
            let key = key.clone();
            tokio::task::spawn_blocking(move || crossagents_core::write_api_key(&home_dir, &key))
                .await
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?
                .map_err(|e| CoreError::Storage(format!("cannot store the key: {e}")))?;
        }

        if !renaming {
            let mut updated = current;
            updated.label = new_label;
            updated.api = api;
            self.store().update_account(&updated).await?;
            self.forget_account_state(&updated.id);
            self.bus
                .publish(EventKind::AccountUpdated {
                    id: updated.id.clone(),
                })
                .await?;
            self.bus
                .publish(EventKind::AccountQuotaUpdated {
                    id: updated.id.clone(),
                })
                .await?;
            if let Ok(provider) = self.provider(&updated.provider).cloned() {
                self.spawn_account_probe(updated.clone(), provider);
            }
            return Ok(updated);
        }

        let mut updated = current.clone();
        updated.id = new_id.clone();
        updated.label = new_label;
        updated.api = api;
        let mut renamed_dir: Option<(PathBuf, PathBuf)> = None;
        if let Some(new_home) = rename_target {
            let old_home = current.home.clone();
            let target_home = new_home.clone();
            let renamed = tokio::task::spawn_blocking(move || -> Result<bool, CoreError> {
                if old_home.exists() {
                    std::fs::rename(&old_home, &target_home)
                        .map_err(|e| CoreError::Storage(format!("无法重命名账号目录：{e}")))?;
                    Ok(true)
                } else {
                    std::fs::create_dir_all(&target_home)
                        .map_err(|e| CoreError::Storage(format!("无法创建目标账号目录：{e}")))?;
                    Ok(false)
                }
            })
            .await
            .map_err(|e| CoreError::Storage(format!("操作账号目录失败：{e}")))??;
            if renamed {
                renamed_dir = Some((current.home.clone(), new_home.clone()));
            }
            updated.home = new_home;
        }

        if let Err(err) = self.store().rename_account(id, &updated).await {
            if let Some((old_dir, new_dir)) = renamed_dir {
                let _ =
                    tokio::task::spawn_blocking(move || std::fs::rename(&new_dir, &old_dir)).await;
            }
            return Err(err);
        }

        migrate_map_key(&mut crate::lock_unpoisoned(&self.observed), id, &new_id);
        migrate_map_key(
            &mut crate::lock_unpoisoned(&self.fingerprint_proxy),
            id,
            &new_id,
        );
        migrate_map_key(&mut crate::lock_unpoisoned(&self.risk), id, &new_id);
        migrate_map_key(&mut crate::lock_unpoisoned(&self.egress_blocks), id, &new_id);
        self.clear_model_reads(id);
        self.clear_model_reads(&new_id);
        crate::lock_unpoisoned(&self.statuses).remove(id);
        crate::lock_unpoisoned(&self.statuses).remove(&new_id);
        crate::lock_unpoisoned(&self.refresh_attempts).remove(id);
        crate::lock_unpoisoned(&self.refresh_attempts).remove(&new_id);
        crate::lock_unpoisoned(&self.default_models).remove(id);
        crate::lock_unpoisoned(&self.default_models).remove(&new_id);

        self.bus
            .publish(EventKind::AccountRemoved { id: id.to_owned() })
            .await?;
        self.bus
            .publish(EventKind::AccountCreated {
                account: updated.clone(),
            })
            .await?;
        if let Ok(provider) = self.provider(&updated.provider).cloned() {
            provider.forget_status(&self.with_effective_proxy(&current));
            self.spawn_account_probe(updated.clone(), provider);
        }
        Ok(updated)
    }

    /// Invalidates provider-side status/model caches and immediately spawns background status
    /// and model discovery probes for `account`.
    fn spawn_account_probe(&self, account: Account, provider: Arc<dyn AccountProvider>) {
        let effective = self.with_effective_proxy(&account);
        provider.forget_status(&effective);
        self.refresh_models(account.clone(), provider.clone());
        self.refresh_status(account, provider);
    }

    /// Forgets the account. Its files stay on disk, except a relay key, which goes. Nothing of
    /// the person's own directories is touched: no account lives there.
    pub(crate) async fn remove(&self, id: &str) -> Result<(), CoreError> {
        let account = self.store().get_account(id).await.ok();
        self.store().delete_account(id).await?;
        if let Some(account) = account.filter(|a| a.api.is_some()) {
            let home_dir = account.home;
            let _ = tokio::task::spawn_blocking(move || crossagents_core::remove_api_key(&home_dir))
                .await;
        }
        self.forget_account_state(id);
        if let Some(mut login) = self.logins.lock().await.remove(id) {
            login.kill();
        }
        self.bus
            .publish(EventKind::AccountRemoved { id: id.to_owned() })
            .await?;
        Ok(())
    }
}

/// The agent behind a vendor session, from the event log.
pub(super) struct Owner {
    pub(super) name: String,
    pub(super) run: Option<RunId>,
}

pub(super) async fn session_owners(store: &dyn Store) -> Result<HashMap<String, Owner>, CoreError> {
    let mut agents: HashMap<AgentId, String> = HashMap::new();
    let mut runs: HashMap<AgentId, RunId> = HashMap::new();
    let mut sessions: Vec<(String, AgentId, Option<RunId>)> = Vec::new();
    let mut after = 0;
    loop {
        let page = store.events_since(after, 1000).await?;
        let Some(last) = page.last() else { break };
        after = last.seq;
        for event in page {
            match event.kind {
                EventKind::AgentCreated { agent } | EventKind::AgentUpdated { agent } => {
                    agents.insert(agent.id, agent.name);
                }
                EventKind::RunCreated { run } => {
                    runs.insert(run.planner, run.id);
                }
                EventKind::TaskStatusChanged {
                    run_id,
                    assignee: Some(agent),
                    ..
                } => {
                    runs.insert(agent, run_id);
                }
                EventKind::AgentSessionStarted { id, session_id } => {
                    sessions.push((session_id, id, runs.get(&id).copied()));
                }
                _ => {}
            }
        }
    }
    Ok(sessions
        .into_iter()
        .filter_map(|(session_id, agent, run)| {
            let name = agents.get(&agent)?.clone();
            Some((session_id, Owner { name, run }))
        })
        .collect())
}

/// A relay's base URL as stored: trimmed, `http(s)://` with a host, no trailing slash.
fn normalized_base_url(raw: &str) -> Result<String, CoreError> {
    let url = raw.trim().trim_end_matches('/');
    let lower = url.to_ascii_lowercase();
    let api = AccountApi {
        base_url: url.to_owned(),
        key_hint: None,
        models: Vec::new(),
    };
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
        || api.host().is_none()
    {
        return Err(CoreError::Conflict(
            "中转地址要写成 http:// 或 https:// 开头的完整地址".into(),
        ));
    }
    Ok(url.to_owned())
}

/// A relay's key: trimmed, not empty, one line.
fn checked_key(raw: &str) -> Result<String, CoreError> {
    let key = raw.trim();
    if key.is_empty() {
        return Err(CoreError::Conflict("密钥不能为空".into()));
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CoreError::Conflict("密钥里不能有空白或换行".into()));
    }
    Ok(key.to_owned())
}

/// A model list as stored: trimmed, no empty names, each once, in the order given.
fn normalized_models(models: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for model in models {
        let model = model.trim();
        if !model.is_empty() && !out.iter().any(|m| m == model) {
            out.push(model.to_owned());
        }
    }
    out
}

/// A new relay account's [`AccountApi`] and the key to store beside it.
fn validated_api(api: &CreateAccountApi) -> Result<(AccountApi, String), CoreError> {
    let key = checked_key(&api.key)?;
    Ok((
        AccountApi {
            base_url: normalized_base_url(&api.base_url)?,
            key_hint: crossagents_core::api_key_hint(&key),
            models: normalized_models(&api.models),
        },
        key,
    ))
}

/// `current`'s relay with `change` applied, and the new key if there is one. A key that is
/// left out (or blank) stays as it is.
fn updated_api(
    current: &Account,
    change: &UpdateAccountApi,
) -> Result<(AccountApi, Option<String>), CoreError> {
    let Some(api) = &current.api else {
        return Err(CoreError::Conflict("该账号不是中转账号".into()));
    };
    let mut api = api.clone();
    if let Some(base_url) = &change.base_url {
        api.base_url = normalized_base_url(base_url)?;
    }
    if let Some(models) = &change.models {
        api.models = normalized_models(models);
    }
    let key = match change.key.as_deref().map(str::trim) {
        Some(key) if !key.is_empty() => Some(checked_key(key)?),
        _ => None,
    };
    if let Some(key) = &key {
        api.key_hint = crossagents_core::api_key_hint(key);
    }
    Ok((api, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossagents_core::{Agent, AgentStatus, NameSource, TaskId, TaskStatus};
    use crossagents_store_sqlite::SqliteStore;

    #[tokio::test]
    async fn session_owners_preserves_per_session_runs_and_agent_renames() {
        let store = SqliteStore::open_in_memory().await.unwrap();
        let mut agent = Agent {
            id: AgentId::new(),
            name: "worker-old".into(),
            name_source: NameSource::Chosen,
            plugin: "codex".into(),
            driver: None,
            model: None,
            home: std::path::PathBuf::from("."),
            cwd: std::path::PathBuf::from("."),
            config: serde_json::Value::Null,
            status: AgentStatus::Stopped,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            topic: None,
            archived_at: None,
        };
        store
            .append_event(EventKind::AgentCreated {
                agent: agent.clone(),
            })
            .await
            .unwrap();
        let run1 = RunId::new();
        let run2 = RunId::new();
        store
            .append_event(EventKind::TaskStatusChanged {
                run_id: run1,
                id: TaskId::new(),
                key: "t1".into(),
                from: TaskStatus::Pending,
                to: TaskStatus::Running,
                assignee: Some(agent.id),
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentSessionStarted {
                id: agent.id,
                session_id: "sess-1".into(),
            })
            .await
            .unwrap();
        agent.name = "worker-new".into();
        store
            .append_event(EventKind::AgentUpdated {
                agent: agent.clone(),
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::TaskStatusChanged {
                run_id: run2,
                id: TaskId::new(),
                key: "t2".into(),
                from: TaskStatus::Pending,
                to: TaskStatus::Running,
                assignee: Some(agent.id),
            })
            .await
            .unwrap();
        store
            .append_event(EventKind::AgentSessionStarted {
                id: agent.id,
                session_id: "sess-2".into(),
            })
            .await
            .unwrap();

        let owners = session_owners(&store).await.unwrap();
        assert_eq!(owners["sess-1"].name, "worker-new");
        assert_eq!(owners["sess-1"].run, Some(run1));
        assert_eq!(owners["sess-2"].name, "worker-new");
        assert_eq!(owners["sess-2"].run, Some(run2));
    }
}
