//! Persistence abstraction.

use async_trait::async_trait;

use crate::account::{Account, EgressRecord};
use crate::claim::AgentClaim;
use crate::error::CoreError;
use crate::event::{Event, EventKind};
use crate::human::{ApprovalRecord, ApprovalSettlement, HumanItem};
use crate::ids::{AgentId, MessageId, RunId, TaskId};
use crate::model::{Agent, AgentStatus, Run, Task};
use crate::note::{Note, NoteScope};
use crate::notify::{PendingNotice, Reminder, Watch};
use crate::tool_lifecycle::{ApprovalDelivery, ApprovalKey, ApprovalResolution, MergeResult};

/// Filters for cross-session full-text search (`Store::search_sessions`).
#[derive(Debug, Clone, Default)]
pub struct SessionSearchQuery {
    pub query: String,
    pub agent: Option<AgentId>,
    pub cwd: Option<String>,
    pub include_archived: bool,
    pub limit: usize,
}

/// One matching message or topic across all stored conversations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionSearchHit {
    pub agent_id: AgentId,
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub cwd: String,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    /// `"user"` | `"assistant"` | `"topic"`
    pub role: String,
    pub snippet: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seq: u64,
}

/// Hub-owned product identity. This is persisted independently of driver configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionDomain {
    Solo,
    Team,
}

/// Persisted identity of a session, including a team session awaiting ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIdentity {
    Solo,
    Team(Option<crate::WorkId>),
}

/// The persistent part of a roster entry, read from one storage snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct RosterSnapshot {
    pub agent: Agent,
    pub identity: SessionIdentity,
    pub last_activity_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[async_trait]
pub trait Store: Send + Sync {
    /// Latest failure proving this account cannot use this model.
    async fn unavailable_model(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
    ) -> Result<Option<String>, CoreError> {
        let _ = (plugin, account, model);
        Ok(None)
    }
    async fn record_unavailable_model(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
        error: &str,
    ) -> Result<(), CoreError> {
        let _ = (plugin, account, model, error);
        Err(CoreError::Unsupported("unavailable models".into()))
    }
    async fn clear_unavailable_model(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
    ) -> Result<(), CoreError> {
        let _ = (plugin, account, model);
        Err(CoreError::Unsupported("unavailable models".into()))
    }

    /// Context windows the CLI reported for this account, by model name.
    async fn context_windows(
        &self,
        plugin: &str,
        account: &str,
    ) -> Result<std::collections::HashMap<String, u64>, CoreError> {
        let _ = (plugin, account);
        Ok(Default::default())
    }
    async fn record_context_window(
        &self,
        plugin: &str,
        account: &str,
        model: &str,
        size: u64,
    ) -> Result<(), CoreError> {
        let _ = (plugin, account, model, size);
        Err(CoreError::Unsupported("context windows".into()))
    }

    /// Fails with [`CoreError::Conflict`] if the name is taken.
    async fn insert_agent(&self, agent: &Agent) -> Result<(), CoreError>;
    /// Creates a new team session, without changing any existing session's identity.
    async fn insert_team_agent(&self, agent: &Agent) -> Result<(), CoreError> {
        let _ = agent;
        Err(CoreError::Unsupported("team session creation".into()))
    }
    /// The persisted session identity; storage failures must propagate to authorization.
    async fn session_domain(&self, id: AgentId) -> Result<SessionDomain, CoreError> {
        let _ = id;
        Err(CoreError::Unsupported("session domain".into()))
    }

    /// Immutable ownership of a team session after its work group has been created.
    async fn team_work(&self, id: AgentId) -> Result<Option<crate::WorkId>, CoreError> {
        let _ = id;
        Err(CoreError::Unsupported("team session ownership".into()))
    }
    /// Actual permission of the last launched worker process (used only to validate adoption).
    async fn worker_session_permission(&self, id: AgentId) -> Result<Option<crate::driver::WorkerSessionPermission>, CoreError> {
        let _ = id;
        Ok(None)
    }
    async fn set_worker_session_permission(&self, id: AgentId, permission: Option<crate::driver::WorkerSessionPermission>) -> Result<(), CoreError> {
        let _ = id;
        if permission.is_some() {
            Err(CoreError::Unsupported("worker session permission receipt".into()))
        } else {
            Ok(())
        }
    }
    async fn get_agent(&self, id: AgentId) -> Result<Agent, CoreError>;
    async fn list_agents(&self) -> Result<Vec<Agent>, CoreError>;
    /// Permission-projected agents, their persistent identity and latest conversation activity.
    async fn roster_snapshot(&self) -> Result<Vec<RosterSnapshot>, CoreError>;
    async fn delete_agent(&self, id: AgentId) -> Result<(), CoreError>;
    async fn update_agent_status(&self, id: AgentId, status: AgentStatus) -> Result<(), CoreError>;
    /// Renames the agent; fails with [`CoreError::Conflict`] if another has the name
    /// (ignoring case).
    async fn rename_agent(
        &self,
        id: AgentId,
        name: &str,
        source: crate::NameSource,
    ) -> Result<(), CoreError> {
        let _ = (id, name, source);
        Err(CoreError::Unsupported("renaming agents".into()))
    }
    /// Sets or clears a conversation's title.
    async fn update_agent_topic(&self, id: AgentId, topic: Option<&str>) -> Result<(), CoreError> {
        let _ = (id, topic);
        Err(CoreError::Unsupported("conversation titles".into()))
    }
    /// Archives the conversation (`Some`) or restores it (`None`).
    async fn set_agent_archived(
        &self,
        id: AgentId,
        at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), CoreError> {
        let _ = (id, at);
        Err(CoreError::Unsupported("archiving agents".into()))
    }
    /// Replaces the agent's model; `None` leaves it to the agent's own default.
    async fn update_agent_model(&self, id: AgentId, model: Option<&str>) -> Result<(), CoreError> {
        let _ = (id, model);
        Err(CoreError::Unsupported("updating agent models".into()))
    }

    /// Moves the agent to another working directory. A live session has to stop first
    /// (`Runtime::place`): the driver resumes it there.
    async fn update_agent_cwd(&self, id: AgentId, cwd: &std::path::Path) -> Result<(), CoreError> {
        let _ = (id, cwd);
        Err(CoreError::Unsupported("moving agents".into()))
    }

    /// Holds `claim.agent_id` for a run. The current Work roster and pending explicit
    /// assignment are checked in the transaction that inserts a new claim.
    /// `None` when it is now held, else the claim already holding it, which stays even
    /// after a roster change.
    async fn claim_agent(&self, claim: &AgentClaim) -> Result<Option<AgentClaim>, CoreError> {
        let _ = claim;
        Err(CoreError::Unsupported("claims".into()))
    }
    /// Lets go of `agent` if `run` holds it; `false` when it did not (another run's claim is
    /// left alone).
    async fn release_agent(&self, agent: AgentId, run: RunId) -> Result<bool, CoreError> {
        let _ = (agent, run);
        Ok(false)
    }
    /// What holds `agent`, if anything.
    async fn claim_of(&self, agent: AgentId) -> Result<Option<AgentClaim>, CoreError> {
        let _ = agent;
        Ok(None)
    }
    /// Every claim, oldest first; only `run`'s when given.
    async fn list_claims(&self, run: Option<RunId>) -> Result<Vec<AgentClaim>, CoreError> {
        let _ = run;
        Ok(Vec::new())
    }

    /// Replaces the agent's plugin-private config (e.g. its reasoning `effort`).
    async fn update_agent_config(
        &self,
        id: AgentId,
        config: &serde_json::Value,
    ) -> Result<(), CoreError> {
        let _ = (id, config);
        Err(CoreError::Unsupported("updating agent config".into()))
    }

    /// Persists the event, assigning its `seq`, `id` and `ts`.
    async fn append_event(&self, kind: EventKind) -> Result<Event, CoreError>;
    /// Events with `seq > after`, oldest first.
    async fn events_since(&self, after: u64, limit: u32) -> Result<Vec<Event>, CoreError>;
    /// Durable MCP receipt observations in global sequence order. SQLite can use the
    /// event-type index instead of reading conversation payloads during Hub recovery.
    async fn mcp_events(&self, after: u64, limit: u32) -> Result<Vec<Event>, CoreError> {
        let mut found = Vec::new();
        let mut cursor = after;
        while found.len() < limit as usize {
            let events = self.events_since(cursor, 1000).await?;
            let Some(last) = events.last() else { break };
            cursor = last.seq;
            for event in events {
                if matches!(
                    event.kind,
                    EventKind::AgentMcpRequest { .. }
                        | EventKind::AgentMcpExecution { .. }
                        | EventKind::AgentMcpCallerDisconnected { .. }
                ) {
                    found.push(event);
                    if found.len() == limit as usize {
                        return Ok(found);
                    }
                }
            }
        }
        Ok(found)
    }
    /// The highest `seq` stored, or 0.
    async fn latest_event_seq(&self) -> Result<u64, CoreError>;
    /// The vendor session id the agent's last session reported (`agent.session_started`).
    /// The default scans the agent's events; stores should override it.
    async fn last_session_id(&self, agent: AgentId) -> Result<Option<String>, CoreError> {
        let mut last = None;
        let mut after = 0;
        loop {
            let page = self.agent_events(agent, after, 500).await?;
            let Some(end) = page.last().map(|e| e.seq) else {
                return Ok(last);
            };
            after = end;
            for event in page {
                if let EventKind::AgentSessionStarted { session_id, .. } = event.kind {
                    last = Some(session_id);
                }
            }
        }
    }

    /// Events about `agent` (see [`EventKind::agent_id`]) with `seq > after`, oldest first.
    /// The default scans every event; stores should override it with an indexed lookup.
    async fn agent_events(
        &self,
        agent: AgentId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<Event>, CoreError> {
        let mut found = Vec::new();
        let mut last = after;
        loop {
            let page = self.events_since(last, 500).await?;
            let Some(end) = page.last().map(|e| e.seq) else {
                return Ok(found);
            };
            last = end;
            for event in page {
                if event.kind.agent_id() == Some(agent) {
                    found.push(event);
                    if found.len() >= limit as usize {
                        return Ok(found);
                    }
                }
            }
        }
    }

    /// Events attributed to `agent` plus shared run/handoff lifecycle events, oldest `seq` first.
    /// The default scans every event; stores should override it with indexed lookups.
    async fn timeline_events(
        &self,
        agent: AgentId,
        after: u64,
        limit: u32,
    ) -> Result<Vec<Event>, CoreError> {
        let mut cursor = after;
        let mut found = Vec::new();
        loop {
            let page = self.events_since(cursor, limit.max(256)).await?;
            if page.is_empty() {
                return Ok(found);
            }
            for event in page {
                cursor = event.seq;
                if event.kind.agent_id() == Some(agent) || event.kind.is_timeline_shared() {
                    found.push(event);
                    if found.len() >= limit as usize {
                        return Ok(found);
                    }
                }
            }
        }
    }

    async fn insert_work(&self, work: &crate::Work) -> Result<(), CoreError> {
        let _ = work;
        Err(CoreError::Unsupported("works".into()))
    }
    async fn get_work(&self, id: crate::WorkId) -> Result<crate::Work, CoreError> {
        Err(CoreError::NotFound {
            kind: "work",
            id: id.to_string(),
        })
    }
    async fn list_works(&self) -> Result<Vec<crate::Work>, CoreError> {
        Ok(Vec::new())
    }
    async fn update_work(&self, work: &crate::Work) -> Result<(), CoreError> {
        let _ = work;
        Err(CoreError::Unsupported("works".into()))
    }
    /// Archives (`Some`) or restores (`None`) a work group, returning the updated record.
    async fn archive_work(
        &self,
        id: crate::WorkId,
        archived_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<crate::Work, CoreError> {
        let _ = (id, archived_at);
        Err(CoreError::Unsupported("works".into()))
    }

    async fn insert_run(&self, run: &Run) -> Result<(), CoreError>;
    async fn get_run(&self, id: RunId) -> Result<Run, CoreError>;
    /// Newest first.
    async fn list_runs(&self) -> Result<Vec<Run>, CoreError>;
    /// Current membership and immutable order, including the seats of deleted rounds.
    async fn round_index(&self) -> Result<std::collections::HashMap<RunId, crate::RoundPlace>, CoreError> {
        let runs = self.list_runs().await?;
        let history = self.list_run_history(None).await?;
        Ok(crate::round_places(&crate::seats_of(&runs, &history)))
    }
    /// Replaces the stored run with `run` (matched by id).
    async fn update_run(&self, run: &Run) -> Result<(), CoreError>;
    /// Deletes the run and everything the store keeps for it: its tasks, the human items and
    /// notes that name it. Events stay, and so does its record in the
    /// workspace's history ([`Store::upsert_run_history`]), marked deleted. Fails with
    /// [`CoreError::NotFound`] when there is no such run.
    async fn delete_run(&self, id: RunId) -> Result<(), CoreError> {
        let _ = id;
        Err(CoreError::Unsupported("deleting runs".into()))
    }

    /// Saves what the run left behind in its workspace's history, or updates the record a
    /// previous write made (idempotent, matched by run id). History outlives the run:
    /// [`Store::delete_run`] never deletes it.
    async fn upsert_run_history(&self, history: &crate::RunHistory) -> Result<(), CoreError> {
        let _ = history;
        Err(CoreError::Unsupported("run history".into()))
    }
    /// What runs left in their workspaces, newest first: one workspace's when `repo` is given,
    /// every workspace's otherwise. Includes runs since deleted.
    async fn list_run_history(
        &self,
        repo: Option<&std::path::Path>,
    ) -> Result<Vec<crate::RunHistory>, CoreError> {
        let _ = repo;
        Ok(Vec::new())
    }

    async fn insert_task(&self, task: &Task) -> Result<(), CoreError>;
    async fn get_task(&self, id: TaskId) -> Result<Task, CoreError>;
    /// In creation order.
    async fn list_tasks(&self, run_id: RunId) -> Result<Vec<Task>, CoreError>;
    async fn update_task(&self, task: &Task) -> Result<(), CoreError>;

    /// Stores only a credential hash; an active duplicate name is a conflict.
    async fn insert_device(
        &self,
        device: &crate::Device,
        token_hash: &str,
    ) -> Result<(), CoreError> {
        let _ = (device, token_hash);
        Err(CoreError::Unsupported("devices".into()))
    }
    async fn list_devices(&self) -> Result<Vec<crate::Device>, CoreError> {
        Err(CoreError::Unsupported("devices".into()))
    }
    async fn device_by_hash(&self, hash: &str) -> Result<Option<crate::Device>, CoreError> {
        let _ = hash;
        Err(CoreError::Unsupported("devices".into()))
    }
    /// Deletes the device (its token stops working at once) and returns it.
    async fn revoke_device(&self, id: &str) -> Result<crate::Device, CoreError> {
        let _ = id;
        Err(CoreError::Unsupported("devices".into()))
    }
    async fn touch_device(&self, id: &str) -> Result<(), CoreError> {
        let _ = id;
        Err(CoreError::Unsupported("devices".into()))
    }
    /// Records the system an active device reported. Writes only when it changed.
    async fn set_device_os(&self, id: &str, os: crate::DeviceOs) -> Result<(), CoreError> {
        let _ = (id, os);
        Err(CoreError::Unsupported("devices".into()))
    }
    /// Changes the permission level of an active (non-revoked) device.
    async fn set_device_level(
        &self,
        id: &str,
        level: crate::DeviceLevel,
    ) -> Result<crate::Device, CoreError> {
        let _ = (id, level);
        Err(CoreError::Unsupported("devices".into()))
    }
    /// Renames an active (non-revoked) device.
    async fn rename_device(&self, id: &str, name: &str) -> Result<crate::Device, CoreError> {
        let _ = (id, name);
        Err(CoreError::Unsupported("devices".into()))
    }

    async fn insert_account(&self, account: &Account) -> Result<(), CoreError>;
    async fn update_account(&self, account: &Account) -> Result<(), CoreError> {
        let _ = account;
        Err(CoreError::Unsupported("update_account".into()))
    }
    async fn rename_account(&self, old_id: &str, account: &Account) -> Result<(), CoreError> {
        let _ = (old_id, account);
        Err(CoreError::Unsupported("rename_account".into()))
    }
    async fn get_account(&self, id: &str) -> Result<Account, CoreError>;
    async fn list_accounts(&self) -> Result<Vec<Account>, CoreError>;
    async fn delete_account(&self, id: &str) -> Result<(), CoreError>;

    /// Records an observation. By default no fingerprint records are stored.
    async fn insert_egress_record(&self, record: &EgressRecord) -> Result<(), CoreError> {
        let _ = record;
        Ok(())
    }

    /// Returns observations in chronological order. The default has no fingerprint records.
    async fn list_egress_records(&self, account: &str) -> Result<Vec<EgressRecord>, CoreError> {
        let _ = account;
        Ok(Vec::new())
    }

    async fn insert_reminder(&self, reminder: &Reminder) -> Result<(), CoreError> {
        let _ = reminder;
        Err(CoreError::Unsupported("reminders".into()))
    }
    /// `owner`'s reminders, or everyone's; soonest first.
    async fn list_reminders(&self, owner: Option<AgentId>) -> Result<Vec<Reminder>, CoreError> {
        let _ = owner;
        Ok(Vec::new())
    }
    /// Fails with [`CoreError::NotFound`] if there is no such reminder.
    async fn delete_reminder(&self, id: &str) -> Result<(), CoreError> {
        Err(CoreError::NotFound {
            kind: "reminder",
            id: id.to_owned(),
        })
    }
    /// Inserts `notice`, or replaces the same agent and topic. A replacement keeps `first_at`
    /// and refreshes the line, class and `updated_at`. Returns the row as stored.
    async fn upsert_pending_notice(
        &self,
        notice: &PendingNotice,
    ) -> Result<PendingNotice, CoreError> {
        let _ = notice;
        Err(CoreError::Unsupported("pending notices".into()))
    }
    /// `agent`'s pending notices, or everyone's, oldest update first.
    async fn list_pending_notices(
        &self,
        agent: Option<AgentId>,
    ) -> Result<Vec<PendingNotice>, CoreError> {
        let _ = agent;
        Ok(Vec::new())
    }
    /// Invalidates exactly this pending version, regardless of its carrier. A replacement
    /// on the same topic is left alone.
    async fn delete_pending_notice(&self, notice: &PendingNotice) -> Result<(), CoreError> {
        let _ = notice;
        Err(CoreError::Unsupported(
            "deleting a pending notice version".into(),
        ))
    }
    /// The message `message` is now carrying these versions. A newer replacement is left alone.
    async fn mark_notices_carried(
        &self,
        agent: AgentId,
        versions: &[(String, chrono::DateTime<chrono::Utc>)],
        message: MessageId,
    ) -> Result<(), CoreError> {
        let _ = (agent, versions, message);
        Ok(())
    }
    /// Returns all still-owned versions from a canceled, unclaimed carrier to the pending
    /// pool without charging a delivery failure.
    async fn release_notice_carrier(&self, message: MessageId) -> Result<(), CoreError> {
        let _ = message;
        Err(CoreError::Unsupported(
            "releasing a pending notice carrier".into(),
        ))
    }
    /// The turn that carried `message` ended. Success deletes those rows. Failure clears
    /// the carry and counts one failed automatic wake.
    async fn settle_carried_notices(
        &self,
        message: MessageId,
        success: bool,
    ) -> Result<(), CoreError> {
        let _ = (message, success);
        Ok(())
    }
    /// Clears the carry on notices whose message is not a turn this hub took over.
    /// That is not a failed wake: the next poll builds one wake from the rows.
    async fn release_stranded_notices(&self, keep: &[MessageId]) -> Result<(), CoreError> {
        let _ = keep;
        Ok(())
    }

    async fn insert_watch(&self, watch: &Watch) -> Result<(), CoreError> {
        let _ = watch;
        Err(CoreError::Unsupported("watches".into()))
    }
    async fn list_watches(&self, owner: Option<AgentId>) -> Result<Vec<Watch>, CoreError> {
        let _ = owner;
        Ok(Vec::new())
    }
    async fn delete_watch(&self, id: &str) -> Result<(), CoreError> {
        Err(CoreError::NotFound {
            kind: "watch",
            id: id.to_owned(),
        })
    }
    /// Inserts or replaces a note (by scope, run and key).
    async fn put_note(&self, note: &Note) -> Result<(), CoreError> {
        let _ = note;
        Err(CoreError::Unsupported("notes".into()))
    }
    async fn get_note(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crate::WorkId>,
        key: &str,
    ) -> Result<Option<Note>, CoreError> {
        let _ = (scope, run_id, work_id, key);
        Ok(None)
    }
    /// Notes of a scope (and run), with keys starting with `prefix`, by key.
    async fn list_notes(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crate::WorkId>,
        prefix: &str,
    ) -> Result<Vec<Note>, CoreError> {
        let _ = (scope, run_id, work_id, prefix);
        Ok(Vec::new())
    }
    async fn delete_note(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crate::WorkId>,
        key: &str,
    ) -> Result<(), CoreError> {
        let _ = (scope, run_id, work_id, key);
        Ok(())
    }
    /// Inserts or replaces (by id) an item for the person.
    async fn put_human_item(&self, item: &HumanItem) -> Result<(), CoreError> {
        let _ = item;
        Err(CoreError::Unsupported("human items".into()))
    }
    async fn get_human_item(&self, id: &str) -> Result<HumanItem, CoreError> {
        Err(CoreError::NotFound {
            kind: "question",
            id: id.to_owned(),
        })
    }
    /// Newest first; only open ones with `open_only`.
    async fn list_human_items(&self, open_only: bool) -> Result<Vec<HumanItem>, CoreError> {
        let _ = open_only;
        Ok(Vec::new())
    }
    /// Inserts an approval and, when present, its human card in one transaction.
    async fn insert_approval(
        &self,
        record: &ApprovalRecord,
        card: Option<&HumanItem>,
    ) -> Result<(), CoreError> {
        let _ = (record, card);
        Err(CoreError::Unsupported("approval records".into()))
    }

    async fn get_approval(&self, key: &ApprovalKey) -> Result<Option<ApprovalRecord>, CoreError> {
        let _ = key;
        Ok(None)
    }

    async fn approval_for_card(&self, id: &str) -> Result<Option<ApprovalRecord>, CoreError> {
        let _ = id;
        Ok(None)
    }

    /// All unresolved approvals, including those whose deadline has passed.
    async fn pending_approvals(&self) -> Result<Vec<ApprovalRecord>, CoreError> {
        Ok(Vec::new())
    }

    /// Commits exactly one resolution and updates the card atomically. The store
    /// checks the actual deadline under its write lock before accepting an answer.
    async fn settle_approval(
        &self,
        key: &ApprovalKey,
        resolution: ApprovalResolution,
    ) -> Result<Option<ApprovalSettlement>, CoreError> {
        let _ = (key, resolution);
        Err(CoreError::Unsupported("approval records".into()))
    }

    /// Records transport evidence independently of the authority's resolution.
    async fn record_approval_delivery(
        &self,
        key: &ApprovalKey,
        delivery: ApprovalDelivery,
    ) -> Result<MergeResult, CoreError> {
        let _ = (key, delivery);
        Err(CoreError::Unsupported("approval records".into()))
    }

    /// The thread and text of a message delivered earlier, if it is known.
    async fn find_message(
        &self,
        id: MessageId,
    ) -> Result<Option<(Option<MessageId>, String)>, CoreError> {
        let _ = id;
        Ok(None)
    }

    /// Full-text search over user inputs, assistant replies and topics across sessions.
    async fn search_sessions(
        &self,
        query: &SessionSearchQuery,
    ) -> Result<Vec<SessionSearchHit>, CoreError> {
        let _ = query;
        Ok(Vec::new())
    }
}
