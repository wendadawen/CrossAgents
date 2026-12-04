//! SQLite implementation of [`crossagents_core::Store`].

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use crossagents_core::human::{ApprovalRecord, ApprovalSettlement};
use crossagents_core::tool_lifecycle::{
    ApprovalDelivery, ApprovalKey, ApprovalResolution, MergeResult,
};
use crossagents_core::{
    Account, Agent, AgentClaim, AgentId, AgentStatus, CoreError, Device, DeviceLevel, DeviceOs,
    EgressRecord, Event, EventKind, HumanItem, MessageId, NameSource, Note, NoteScope,
    PendingNotice, Reminder, Run, RunHistory, RunId, SessionSearchHit, SessionSearchQuery, Store,
    Task, TaskId, Watch, Work, WorkId,
};
use sqlx::SqlitePool;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous,
};

mod accounts;
mod agents;
mod devices;
mod events;
mod host_delivery;
mod notices;
mod search;
mod sql_enum;
mod works;

pub(crate) use sql_enum::{SqlEnum, enum_from};

#[cfg(test)]
mod tests;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub struct SqliteStore {
    pub(crate) pool: SqlitePool,
    pub(crate) search_sync: tokio::sync::Mutex<()>,
}

impl SqliteStore {
    /// Opens (creating if needed) the database file and applies pending migrations.
    pub async fn open(path: &Path) -> Result<Self, CoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(15))
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(16)
            .connect_with(options)
            .await
            .map_err(storage)?;
        Self::migrate(pool).await
    }

    /// A private in-memory database, for tests.
    pub async fn open_in_memory() -> Result<Self, CoreError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .map_err(storage)?
            .foreign_keys(true);
        // Every connection to `:memory:` is a separate database, so use exactly one.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(storage)?;
        Self::migrate(pool).await
    }

    async fn migrate(pool: SqlitePool) -> Result<Self, CoreError> {
        MIGRATOR.run(&pool).await.map_err(migration_failed)?;
        Ok(Self {
            pool,
            search_sync: tokio::sync::Mutex::new(()),
        })
    }

    #[cfg(test)]
    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// A migration that failed because the database carries one this build does not know: the file
/// was written by a newer CrossAgents (a dev hub, or an upgraded install). Said plainly, because
/// `hub start` runs the hub with stderr discarded: this sentence is all the user gets in
/// `hub.log` and on the GUI's offline page.
fn migration_failed(err: sqlx::migrate::MigrateError) -> CoreError {
    match err {
        sqlx::migrate::MigrateError::VersionMissing(version) => CoreError::Storage(format!(
            "the database comes from a newer CrossAgents (it has migration {version}, this build \
             knows up to {}); upgrade CrossAgents to open it",
            known_migration()
        )),
        other => storage(other),
    }
}

/// The highest migration this build ships.
fn known_migration() -> i64 {
    MIGRATOR
        .migrations
        .iter()
        .map(|m| m.version)
        .max()
        .unwrap_or(0)
}

pub(crate) fn storage(err: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(err.to_string())
}

pub(crate) fn time_from(s: &str) -> Result<DateTime<Utc>, CoreError> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(storage)
}

pub(crate) fn not_found(id: AgentId) -> CoreError {
    CoreError::NotFound {
        kind: "agent",
        id: id.to_string(),
    }
}

#[async_trait]
impl Store for SqliteStore {
    async fn unavailable_model(&self, plugin: &str, account: &str, model: &str) -> Result<Option<String>, CoreError> {
        self.unavailable_model_impl(plugin, account, model).await
    }
    async fn record_unavailable_model(&self, plugin: &str, account: &str, model: &str, error: &str) -> Result<(), CoreError> {
        self.record_unavailable_model_impl(plugin, account, model, error).await
    }
    async fn clear_unavailable_model(&self, plugin: &str, account: &str, model: &str) -> Result<(), CoreError> {
        self.clear_unavailable_model_impl(plugin, account, model).await
    }
    async fn context_windows(&self, plugin: &str, account: &str) -> Result<HashMap<String, u64>, CoreError> {
        self.context_windows_impl(plugin, account).await
    }
    async fn record_context_window(&self, plugin: &str, account: &str, model: &str, size: u64) -> Result<(), CoreError> {
        self.record_context_window_impl(plugin, account, model, size).await
    }
    async fn insert_agent(&self, agent: &Agent) -> Result<(), CoreError> {
        self.insert_agent_impl(agent, crossagents_core::SessionDomain::Solo).await
    }
    async fn insert_team_agent(&self, agent: &Agent) -> Result<(), CoreError> {
        self.insert_agent_impl(agent, crossagents_core::SessionDomain::Team).await
    }
    async fn session_domain(&self, id: AgentId) -> Result<crossagents_core::SessionDomain, CoreError> {
        self.session_domain_impl(id).await
    }
    async fn team_work(&self, id: AgentId) -> Result<Option<WorkId>, CoreError> {
        self.team_work_impl(id).await
    }
    async fn worker_session_permission(&self, id: AgentId) -> Result<Option<crossagents_core::driver::WorkerSessionPermission>, CoreError> {
        self.worker_session_permission_impl(id).await
    }
    async fn set_worker_session_permission(&self, id: AgentId, permission: Option<crossagents_core::driver::WorkerSessionPermission>) -> Result<(), CoreError> {
        self.set_worker_session_permission_impl(id, permission).await
    }
    async fn get_agent(&self, id: AgentId) -> Result<Agent, CoreError> {
        self.get_agent_impl(id).await
    }
    async fn list_agents(&self) -> Result<Vec<Agent>, CoreError> {
        self.list_agents_impl().await
    }
    async fn roster_snapshot(&self) -> Result<Vec<crossagents_core::store::RosterSnapshot>, CoreError> {
        self.roster_snapshot_impl().await
    }
    async fn delete_agent(&self, id: AgentId) -> Result<(), CoreError> {
        self.delete_agent_impl(id).await
    }
    async fn claim_agent(&self, claim: &AgentClaim) -> Result<Option<AgentClaim>, CoreError> {
        self.claim_agent_impl(claim).await
    }
    async fn release_agent(&self, agent: AgentId, run: RunId) -> Result<bool, CoreError> {
        self.release_agent_impl(agent, run).await
    }
    async fn claim_of(&self, agent: AgentId) -> Result<Option<AgentClaim>, CoreError> {
        self.claim_of_impl(agent).await
    }
    async fn list_claims(&self, run: Option<RunId>) -> Result<Vec<AgentClaim>, CoreError> {
        self.list_claims_impl(run).await
    }
    async fn rename_agent(&self, id: AgentId, name: &str, source: NameSource) -> Result<(), CoreError> {
        self.rename_agent_impl(id, name, source).await
    }
    async fn update_agent_topic(&self, id: AgentId, topic: Option<&str>) -> Result<(), CoreError> {
        self.update_agent_topic_impl(id, topic).await
    }
    async fn set_agent_archived(&self, id: AgentId, at: Option<DateTime<Utc>>) -> Result<(), CoreError> {
        self.set_agent_archived_impl(id, at).await
    }
    async fn update_agent_model(&self, id: AgentId, model: Option<&str>) -> Result<(), CoreError> {
        self.update_agent_model_impl(id, model).await
    }
    async fn update_agent_cwd(&self, id: AgentId, cwd: &Path) -> Result<(), CoreError> {
        self.update_agent_cwd_impl(id, cwd).await
    }
    async fn update_agent_config(&self, id: AgentId, config: &serde_json::Value) -> Result<(), CoreError> {
        self.update_agent_config_impl(id, config).await
    }
    async fn update_agent_status(&self, id: AgentId, status: AgentStatus) -> Result<(), CoreError> {
        self.update_agent_status_impl(id, status).await
    }
    async fn append_event(&self, kind: EventKind) -> Result<Event, CoreError> {
        self.append_event_impl(kind).await
    }
    async fn latest_event_seq(&self) -> Result<u64, CoreError> {
        self.latest_event_seq_impl().await
    }
    async fn events_since(&self, after: u64, limit: u32) -> Result<Vec<Event>, CoreError> {
        self.events_since_impl(after, limit).await
    }
    async fn mcp_events(&self, after: u64, limit: u32) -> Result<Vec<Event>, CoreError> {
        self.mcp_events_impl(after, limit).await
    }
    async fn insert_reminder(&self, reminder: &Reminder) -> Result<(), CoreError> {
        self.insert_reminder_impl(reminder).await
    }
    async fn list_reminders(&self, owner: Option<AgentId>) -> Result<Vec<Reminder>, CoreError> {
        self.list_reminders_impl(owner).await
    }
    async fn delete_reminder(&self, id: &str) -> Result<(), CoreError> {
        self.delete_reminder_impl(id).await
    }
    async fn upsert_pending_notice(&self, notice: &PendingNotice) -> Result<PendingNotice, CoreError> {
        self.upsert_pending_notice_impl(notice).await
    }
    async fn list_pending_notices(&self, agent: Option<AgentId>) -> Result<Vec<PendingNotice>, CoreError> {
        self.list_pending_notices_impl(agent).await
    }
    async fn delete_pending_notice(&self, notice: &PendingNotice) -> Result<(), CoreError> {
        self.delete_pending_notice_impl(notice).await
    }
    async fn mark_notices_carried(&self, agent: AgentId, versions: &[(String, DateTime<Utc>)], message: MessageId) -> Result<(), CoreError> {
        self.mark_notices_carried_impl(agent, versions, message).await
    }
    async fn release_notice_carrier(&self, message: MessageId) -> Result<(), CoreError> {
        self.release_notice_carrier_impl(message).await
    }
    async fn settle_carried_notices(&self, message: MessageId, success: bool) -> Result<(), CoreError> {
        self.settle_carried_notices_impl(message, success).await
    }
    async fn release_stranded_notices(&self, keep: &[MessageId]) -> Result<(), CoreError> {
        self.release_stranded_notices_impl(keep).await
    }
    async fn insert_watch(&self, watch: &Watch) -> Result<(), CoreError> {
        self.insert_watch_impl(watch).await
    }
    async fn list_watches(&self, owner: Option<AgentId>) -> Result<Vec<Watch>, CoreError> {
        self.list_watches_impl(owner).await
    }
    async fn delete_watch(&self, id: &str) -> Result<(), CoreError> {
        self.delete_watch_impl(id).await
    }
    async fn put_note(&self, note: &Note) -> Result<(), CoreError> {
        self.put_note_impl(note).await
    }
    async fn get_note(&self, scope: NoteScope, run_id: Option<RunId>, work_id: Option<WorkId>, key: &str) -> Result<Option<Note>, CoreError> {
        self.get_note_impl(scope, run_id, work_id, key).await
    }
    async fn list_notes(&self, scope: NoteScope, run_id: Option<RunId>, work_id: Option<WorkId>, prefix: &str) -> Result<Vec<Note>, CoreError> {
        self.list_notes_impl(scope, run_id, work_id, prefix).await
    }
    async fn delete_note(&self, scope: NoteScope, run_id: Option<RunId>, work_id: Option<WorkId>, key: &str) -> Result<(), CoreError> {
        self.delete_note_impl(scope, run_id, work_id, key).await
    }
    async fn insert_approval(
        &self,
        record: &ApprovalRecord,
        card: Option<&HumanItem>,
    ) -> Result<(), CoreError> {
        self.insert_approval_impl(record, card).await
    }

    async fn get_approval(&self, key: &ApprovalKey) -> Result<Option<ApprovalRecord>, CoreError> {
        self.get_approval_impl(key).await
    }

    async fn approval_for_card(&self, id: &str) -> Result<Option<ApprovalRecord>, CoreError> {
        self.approval_for_card_impl(id).await
    }

    async fn pending_approvals(&self) -> Result<Vec<ApprovalRecord>, CoreError> {
        self.pending_approvals_impl().await
    }

    async fn settle_approval(
        &self,
        key: &ApprovalKey,
        resolution: ApprovalResolution,
    ) -> Result<Option<ApprovalSettlement>, CoreError> {
        self.settle_approval_impl(key, resolution).await
    }

    async fn record_approval_delivery(
        &self,
        key: &ApprovalKey,
        delivery: ApprovalDelivery,
    ) -> Result<MergeResult, CoreError> {
        self.record_approval_delivery_impl(key, delivery).await
    }

    async fn put_human_item(&self, item: &HumanItem) -> Result<(), CoreError> {
        self.put_human_item_impl(item).await
    }
    async fn get_human_item(&self, id: &str) -> Result<HumanItem, CoreError> {
        self.get_human_item_impl(id).await
    }
    async fn list_human_items(&self, open_only: bool) -> Result<Vec<HumanItem>, CoreError> {
        self.list_human_items_impl(open_only).await
    }
    async fn find_message(&self, id: MessageId) -> Result<Option<(Option<MessageId>, String)>, CoreError> {
        self.find_message_impl(id).await
    }
    async fn last_session_id(&self, agent: AgentId) -> Result<Option<String>, CoreError> {
        self.last_session_id_impl(agent).await
    }
    async fn agent_events(&self, agent: AgentId, after: u64, limit: u32) -> Result<Vec<Event>, CoreError> {
        self.agent_events_impl(agent, after, limit).await
    }

    async fn timeline_events(&self, agent: AgentId, after: u64, limit: u32) -> Result<Vec<Event>, CoreError> {
        self.timeline_events_impl(agent, after, limit).await
    }
    async fn insert_work(&self, work: &Work) -> Result<(), CoreError> {
        self.insert_work_impl(work).await
    }
    async fn get_work(&self, id: WorkId) -> Result<Work, CoreError> {
        self.get_work_impl(id).await
    }
    async fn list_works(&self) -> Result<Vec<Work>, CoreError> {
        self.list_works_impl().await
    }
    async fn update_work(&self, work: &Work) -> Result<(), CoreError> {
        self.update_work_impl(work).await
    }
    async fn archive_work(&self, id: WorkId, archived_at: Option<DateTime<Utc>>) -> Result<Work, CoreError> {
        self.archive_work_impl(id, archived_at).await
    }
    async fn insert_run(&self, run: &Run) -> Result<(), CoreError> {
        self.insert_run_impl(run).await
    }
    async fn get_run(&self, id: RunId) -> Result<Run, CoreError> {
        self.get_run_impl(id).await
    }
    async fn list_runs(&self) -> Result<Vec<Run>, CoreError> {
        self.list_runs_impl().await
    }
    async fn update_run(&self, run: &Run) -> Result<(), CoreError> {
        self.update_run_impl(run).await
    }
    async fn delete_run(&self, id: RunId) -> Result<(), CoreError> {
        self.delete_run_impl(id).await
    }
    async fn upsert_run_history(&self, history: &RunHistory) -> Result<(), CoreError> {
        self.upsert_run_history_impl(history).await
    }
    async fn list_run_history(&self, repo: Option<&Path>) -> Result<Vec<RunHistory>, CoreError> {
        self.list_run_history_impl(repo).await
    }
    async fn insert_task(&self, task: &Task) -> Result<(), CoreError> {
        self.insert_task_impl(task).await
    }
    async fn get_task(&self, id: TaskId) -> Result<Task, CoreError> {
        self.get_task_impl(id).await
    }
    async fn list_tasks(&self, run_id: RunId) -> Result<Vec<Task>, CoreError> {
        self.list_tasks_impl(run_id).await
    }
    async fn update_task(&self, task: &Task) -> Result<(), CoreError> {
        self.update_task_impl(task).await
    }
    async fn insert_device(&self, d: &Device, hash: &str) -> Result<(), CoreError> {
        self.insert_device_impl(d, hash).await
    }
    async fn list_devices(&self) -> Result<Vec<Device>, CoreError> {
        self.list_devices_impl().await
    }
    async fn device_by_hash(&self, hash: &str) -> Result<Option<Device>, CoreError> {
        self.device_by_hash_impl(hash).await
    }
    async fn revoke_device(&self, id: &str) -> Result<Device, CoreError> {
        self.revoke_device_impl(id).await
    }
    async fn touch_device(&self, id: &str) -> Result<(), CoreError> {
        self.touch_device_impl(id).await
    }
    async fn set_device_os(&self, id: &str, os: DeviceOs) -> Result<(), CoreError> {
        self.set_device_os_impl(id, os).await
    }
    async fn set_device_level(&self, id: &str, level: DeviceLevel) -> Result<Device, CoreError> {
        self.set_device_level_impl(id, level).await
    }
    async fn rename_device(&self, id: &str, name: &str) -> Result<Device, CoreError> {
        self.rename_device_impl(id, name).await
    }
    async fn insert_account(&self, account: &Account) -> Result<(), CoreError> {
        self.insert_account_impl(account).await
    }
    async fn update_account(&self, account: &Account) -> Result<(), CoreError> {
        self.update_account_impl(account).await
    }
    async fn rename_account(&self, old_id: &str, account: &Account) -> Result<(), CoreError> {
        self.rename_account_impl(old_id, account).await
    }
    async fn get_account(&self, id: &str) -> Result<Account, CoreError> {
        self.get_account_impl(id).await
    }
    async fn list_accounts(&self) -> Result<Vec<Account>, CoreError> {
        self.list_accounts_impl().await
    }
    async fn delete_account(&self, id: &str) -> Result<(), CoreError> {
        self.delete_account_impl(id).await
    }
    async fn insert_egress_record(&self, record: &EgressRecord) -> Result<(), CoreError> {
        self.insert_egress_record_impl(record).await
    }
    async fn list_egress_records(&self, account: &str) -> Result<Vec<EgressRecord>, CoreError> {
        self.list_egress_records_impl(account).await
    }
    async fn search_sessions(&self, query: &SessionSearchQuery) -> Result<Vec<SessionSearchHit>, CoreError> {
        self.search_sessions_impl(query).await
    }
}
