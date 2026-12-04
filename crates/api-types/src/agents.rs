use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::stated;
use crossagents_core::{Agent, AgentCommand, AgentId, ClaimRole, QueuedReason, RunId, TaskId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateAgentRequest {
    /// What people and teammates call it (e.g. "Luna"); a taken name gets an ordinal
    /// ("Luna 2"). Absent: the hub makes one up (`name_source: generated`).
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    /// A conversation's title (chat mode), e.g. its first message.
    #[serde(default)]
    #[ts(optional)]
    pub topic: Option<String>,
    pub plugin: String,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The agent's working directory. Empty: a new one under the hub home (`chats/<name>`),
    /// for a chat outside any project.
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub config: serde_json::Value,
    /// When true and `cwd` is a git repository, create an isolated git worktree for this session.
    #[serde(default)]
    #[ts(optional)]
    pub worktree: Option<bool>,
}

/// Whether the native Cursor driver can select ACP for an MCP-equipped session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorMcpStatus {
    Controlled,
    ExplicitBypassRequired,
    HeadlessHistory,
    InvalidAcpId,
    /// An ACP conversation requires the same explicit unrestricted permission on resume.
    AcpResumeRestricted,
    /// Protocol and policy permit ACP. CLI, login and individual tool success are not implied.
    AcpEligible,
}

#[derive(Debug, Clone, PartialEq, TS)]
#[ts(export)]
pub struct ListAgentsResponse {
    #[ts(
        type = "Array<import('./Agent').Agent & { session_domain: 'solo' | 'team', team_work_id: string | null, last_activity_at: string | null, unusable?: string, unguarded: boolean, cursor_mcp?: 'controlled' | 'explicit_bypass_required' | 'headless_history' | 'invalid_acp_id' | 'acp_resume_restricted' | 'acp_eligible', delivery: import('./DeliveryStatus').DeliveryStatus, now?: { kind: 'lead' | 'working' | 'reviewing', run_id: string, run_title: string, task_key: string | null } | null }>"
    )]
    pub agents: Vec<Agent>,
    #[ts(skip)]
    pub domains: Vec<crossagents_core::SessionDomain>,
    #[ts(skip)]
    pub team_work_ids: Vec<Option<crossagents_core::WorkId>>,
    /// The latest persisted session interaction, absent for a conversation with no activity yet.
    #[ts(skip)]
    pub last_activity_at: Vec<Option<DateTime<Utc>>>,
    #[ts(skip)]
    pub unusable: Vec<Option<String>>,
    #[ts(skip)]
    pub unguarded: Vec<bool>,
    #[ts(skip)]
    pub cursor_mcp: Vec<Option<CursorMcpStatus>>,
    #[ts(skip)]
    pub delivery: Vec<crossagents_core::DeliveryStatus>,
    /// What each agent is doing now (its claim), `None` when idle.
    #[ts(skip)]
    pub now: Vec<Option<crossagents_core::AgentNow>>,
}

impl<'de> Deserialize<'de> for ListAgentsResponse {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(flatten)]
            agent: Agent,
            session_domain: crossagents_core::SessionDomain,
            team_work_id: Option<crossagents_core::WorkId>,
            last_activity_at: Option<DateTime<Utc>>,
            #[serde(default)]
            unusable: Option<String>,
            #[serde(default)]
            unguarded: bool,
            #[serde(default)]
            cursor_mcp: Option<CursorMcpStatus>,
            delivery: crossagents_core::DeliveryStatus,
            #[serde(default)]
            now: Option<crossagents_core::AgentNow>,
        }
        #[derive(Deserialize)]
        struct Response {
            agents: Vec<Entry>,
        }
        let entries = Response::deserialize(deserializer)?.agents;
        let mut out = Self {
            agents: Vec::new(),
            domains: Vec::new(),
            team_work_ids: Vec::new(),
            last_activity_at: Vec::new(),
            unusable: Vec::new(),
            unguarded: Vec::new(),
            cursor_mcp: Vec::new(),
            delivery: Vec::new(),
            now: Vec::new(),
        };
        for e in entries {
            out.agents.push(e.agent);
            out.domains.push(e.session_domain);
            out.team_work_ids.push(e.team_work_id);
            out.last_activity_at.push(e.last_activity_at);
            out.unusable.push(e.unusable);
            out.unguarded.push(e.unguarded);
            out.cursor_mcp.push(e.cursor_mcp);
            out.delivery.push(e.delivery);
            out.now.push(e.now);
        }
        Ok(out)
    }
}

impl Serialize for ListAgentsResponse {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Entry<'a> {
            #[serde(flatten)]
            agent: &'a Agent,
            session_domain: crossagents_core::SessionDomain,
            team_work_id: Option<crossagents_core::WorkId>,
            last_activity_at: Option<DateTime<Utc>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            unusable: Option<&'a str>,
            unguarded: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            cursor_mcp: Option<CursorMcpStatus>,
            delivery: crossagents_core::DeliveryStatus,
            now: Option<&'a crossagents_core::AgentNow>,
        }
        #[derive(Serialize)]
        struct Response<'a> {
            agents: Vec<Entry<'a>>,
        }
        if self.domains.len() != self.agents.len() || self.team_work_ids.len() != self.agents.len() {
            return Err(serde::ser::Error::custom("agent roster is missing session identity"));
        }
        if self.last_activity_at.len() != self.agents.len() {
            return Err(serde::ser::Error::custom("agent roster is missing session activity"));
        }
        let agents = self
            .agents
            .iter()
            .enumerate()
            .map(|(i, agent)| Entry {
                agent,
                session_domain: self.domains[i],
                team_work_id: self.team_work_ids[i],
                last_activity_at: self.last_activity_at[i],
                unusable: self.unusable.get(i).and_then(Option::as_deref),
                unguarded: self.unguarded.get(i).copied().unwrap_or(false),
                cursor_mcp: self.cursor_mcp.get(i).copied().flatten(),
                delivery: self.delivery.get(i).copied().unwrap_or_default(),
                now: self.now.get(i).and_then(Option::as_ref),
            })
            .collect();
        Response { agents }.serialize(serializer)
    }
}

/// `POST /v1/agents/{key}/name`: a person renames the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RenameAgentRequest {
    pub name: String,
}

/// `POST /v1/agents/{key}/topic`: the conversation's title; empty or absent clears it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetTopicRequest {
    #[serde(default)]
    pub topic: Option<String>,
}

/// `POST /v1/agents/{key}/archive`: archive the conversation (and its team) or restore it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArchiveAgentRequest {
    pub archived: bool,
}

/// `POST /v1/agents/{key}/settings`. `setting_sources`: which
/// of Claude Code's settings it loads, comma-separated from `user`, `project`, `local`
/// (empty: none); `None` goes back to the default (`project,local`). `allow_hooks`: whether
/// hooks from those files may run, default off; `None` leaves it as it is.
/// Both are read only at launch, so an idle session is restarted after a change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSettingsRequest {
    pub setting_sources: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub allow_hooks: Option<bool>,
    /// Absent keeps the current override; null follows the run or default.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(
        optional,
        type = "import('./PermissionPolicy').PermissionPolicy | null"
    )]
    pub permission: Option<Option<crossagents_core::PermissionPolicy>>,
    /// Absent keeps the current proxy override; null follows the account or system default;
    /// `"direct"` forces a direct connection; `"http://..."` uses that proxy for this agent.
    #[serde(default, deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "string | null")]
    pub proxy: Option<Option<String>>,
}

/// `POST /v1/agents/{key}/model`. `None` leaves the model to the agent's own default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetModelRequest {
    pub model: Option<String>,
    /// Reasoning effort for the following turns (e.g. "low", "high"); absent keeps the
    /// current one, empty goes back to the model's default. Kept in `config.effort`.
    #[serde(default)]
    #[ts(optional)]
    pub effort: Option<String>,
    /// Speed tier for the following turns (a `ModelSpeed::id`, e.g. "priority"); absent keeps
    /// the current one, empty goes back to the standard speed. Kept in `config.speed`.
    #[serde(default)]
    #[ts(optional)]
    pub speed: Option<String>,
}

/// `POST /v1/agents/{key}/cwd`: moves a session to another working directory (rehoming a
/// standalone chat into a project, or moving between projects).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetCwdRequest {
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SendMessageRequest {
    pub text: String,
    /// Put the message ahead of everything waiting and interrupt the running turn.
    #[serde(default)]
    #[ts(optional)]
    pub now: Option<bool>,
    /// Hand the message to the running turn: the model reads it at its next tool boundary.
    /// Falls back to the queue when no turn runs or the driver cannot steer.
    #[serde(default)]
    #[ts(optional)]
    pub steer: Option<bool>,
    /// Files sent with the message: at most
    /// [`MAX_ATTACHMENTS`], each at most [`MAX_ATTACHMENT_BYTES`], of [`attachment_mime_ok`]
    /// types.
    #[serde(default)]
    #[ts(optional)]
    pub attachments: Option<Vec<AttachmentUpload>>,
    /// The sender's id for this message, fixed once and reused on a retry: the hub then
    /// answers a repeat with the first delivery instead of starting another turn
    #[serde(default)]
    #[ts(optional)]
    pub client_message_id: Option<crossagents_core::MessageId>,
}

/// Limits on a message's files, the same in the hub and the GUI.
pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_ATTACHMENTS_TOTAL: usize = 40 * 1024 * 1024;

/// Whether a file of this type can be sent with a message.
pub fn attachment_mime_ok(mime: &str) -> bool {
    crossagents_core::AttachmentKind::of_mime(mime).is_some()
}

/// A file as the client sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AttachmentUpload {
    pub name: String,
    pub mime: String,
    /// The bytes, base64 (standard alphabet, padded).
    pub data: String,
}

/// `GET /v1/agents/{key}/attachments/{id}`: one file sent to the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AttachmentContent {
    pub id: String,
    pub mime: String,
    #[ts(type = "number")]
    pub size: u64,
    /// The bytes, base64.
    pub data: String,
    /// Byte offset of `data` when fetched in chunks (`?offset=&limit=`); absent for whole-file reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub offset: Option<u64>,
    /// Whether this chunk reaches the end of the file (`true` for whole-file reads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub eof: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SendMessageResponse {
    /// Identifies the turn that answers this message in `agent.turn_*` events.
    pub message_id: crossagents_core::MessageId,
    /// `true` if the message waits behind the agent's current work.
    pub queued: bool,
    /// `true` if it went into the running turn (`agent.steered`); `queued` is then `false`.
    #[serde(default)]
    pub steered: bool,
    /// Why it waits (or why a steer did not go in), for clients to show; absent when it
    /// started at once with nothing to explain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queued_reason: Option<QueuedReason>,
}

/// `GET /v1/agents/{key}/execution`: what the session works on for a run now, if anything. `POST …/execution/interrupt` stops it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExecutionResponse {
    pub execution: Option<AgentExecution>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentExecution {
    pub run_id: RunId,
    pub run_title: String,
    /// `None` while it leads the run.
    pub task_id: Option<TaskId>,
    pub task_key: Option<String>,
    pub role: ClaimRole,
    /// An execution session started for this, rather than the agent itself.
    pub fresh: bool,
    pub since: DateTime<Utc>,
}

/// `GET /v1/agents/{key}/resume-command`: the command that carries the
/// session on in its own CLI, in a terminal, by the same session id. Read-only: the hub runs
/// nothing. `command` is `None` when it cannot be done, and `unavailable` says why.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResumeCommandResponse {
    /// Ready to paste into `shell`.
    pub command: Option<String>,
    pub unavailable: Option<String>,
    /// What `command` is written for: `powershell` on Windows, `sh` elsewhere.
    pub shell: String,
    /// The directory it runs in: where the session works now.
    pub cwd: String,
    pub session_id: Option<String>,
    /// What the command sets: the account's config directory and the proxy, never a token.
    pub env: Vec<ResumeEnv>,
    /// What to know before running it (where the session file is, that the hub has it open).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResumeEnv {
    pub name: String,
    pub value: String,
}

/// `GET /v1/agents/{key}/commands`: the slash commands and skills the agent's own CLI brings
/// (Claude Code's `system/init`), for a GUI to offer next to its input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentCommandsResponse {
    pub commands: Vec<AgentCommand>,
    /// The CLI reported them: a session is running and named its own.
    pub known: bool,
    /// Why they are not known, in one sentence for people (`known` is false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListNotesResponse {
    pub notes: Vec<crossagents_core::Note>,
}

/// `GET /v1/background`: what the hub is keeping going behind the conversations: the
/// agents' reminders, their watches, and the tasks whose checks are running now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackgroundResponse {
    /// Soonest first.
    pub reminders: Vec<BackgroundReminder>,
    /// Newest first.
    pub watches: Vec<BackgroundWatch>,
    /// Tasks in `verifying`, longest-running first.
    pub verifying: Vec<VerifyingTask>,
}

/// A reminder an agent set (`remind_set`), with what the board shows about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackgroundReminder {
    pub reminder: crossagents_core::Reminder,
    /// The owner's name, or its id when it is gone.
    pub owner_name: String,
    /// The linked task's key, when there is one.
    pub task_key: Option<String>,
    /// The run it belongs to: the linked task's, else the owner's.
    pub run_id: Option<RunId>,
}

/// A watch an agent keeps (`watch`) on a task or a teammate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackgroundWatch {
    pub watch: crossagents_core::Watch,
    pub owner_name: String,
    /// The watched task's `#key` or the watched agent's name; its id when it is gone.
    pub target_name: String,
    /// The run it belongs to: the watched task's, else the owner's.
    pub run_id: Option<RunId>,
}

/// A task whose acceptance checks the hub is running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VerifyingTask {
    pub task_id: TaskId,
    pub run_id: RunId,
    pub run_title: String,
    pub key: String,
    pub title: String,
    pub assignee: Option<AgentId>,
    pub assignee_name: Option<String>,
    /// How many checks it runs.
    pub checks: u32,
    /// When it entered `verifying` (its last update).
    pub since: DateTime<Utc>,
}

/// `POST /v1/questions/{id}/answer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AnswerRequest {
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ListQuestionsResponse {
    pub items: Vec<crossagents_core::HumanItem>,
}
