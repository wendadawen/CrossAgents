use serde::{Deserialize, Serialize};

use super::types::{
    AccountCandidate, BrowserAgent, CarriedNotice, DeliveryStatus, DiffSource, MessageSource,
    QueuedReason, RoundNotice, RoundSource, ToolOrphanReason,
};
use crate::account::Account;
use crate::driver::{
    ExitCause, OutputStream, PermissionDecision, RateLimits, StopReason, TokenUsage, ToolDetail,
    ToolStatus,
};
use crate::human::HumanItem;
use crate::ids::{AgentId, MessageId, RunId, TaskId};
use crate::model::{Agent, AgentStatus, CheckResult, Landing, Run, RunStatus};
use crate::note::NoteScope;
use crate::state::TaskStatus;
use crate::tool_lifecycle::{
    ApprovalDelivery, ApprovalKey, ApprovalResolution, McpExecutionKey, McpRequestKey,
    ProtocolToolCallLink, SessionInstanceId, ToolCallKey, ToolLifecycle,
};

mod work;

work::with_work_events! {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[cfg_attr(feature = "ts", derive(ts_rs::TS))]
    #[serde(tag = "type", content = "data")]
    pub enum EventKind {
        before {
            #[serde(rename = "device.created")]
            DeviceCreated { device: crate::Device },
            #[serde(rename = "device.revoked")]
            DeviceRevoked { device: crate::Device },
            /// A device's permission level or metadata was updated.
            #[serde(rename = "device.updated")]
            DeviceUpdated { device: crate::Device },
            /// The hub's metadata changed (emitted on hub rename).
            #[serde(rename = "hub.changed")]
            HubChanged { id: String },
            #[serde(rename = "hub.started")]
            HubStarted { version: String },
            #[serde(rename = "hub.stopping")]
            HubStopping,
            #[serde(rename = "agent.created")]
            AgentCreated { agent: Agent },
            /// An agent's record changed; `agent` is the new record.
            #[serde(rename = "agent.updated")]
            AgentUpdated { agent: Agent },
            #[serde(rename = "agent.removed")]
            AgentRemoved { id: AgentId, name: String },
            #[serde(rename = "agent.status_changed")]
            AgentStatusChanged {
                id: AgentId,
                from: AgentStatus,
                to: AgentStatus,
            },
            /// What the agent's session does with messages now: the same [`DeliveryStatus`] the
            /// transcript carries, so clients need not work it out from other events
            #[serde(rename = "agent.delivery_changed")]
            AgentDeliveryChanged {
                id: AgentId,
                delivery: DeliveryStatus,
                /// Actual inbox order. Absent in events written before queue snapshots.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                pending: Option<Vec<MessageId>>,
            },
            /// A message for the agent was accepted; `queued` if it waits for the current turn.
            #[serde(rename = "agent.input")]
            AgentInput {
                id: AgentId,
                message_id: MessageId,
                text: String,
                queued: bool,
                /// Who sent it; absent for a person.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                from: Option<MessageSource>,
                /// The message this one answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                reply_to: Option<MessageId>,
                /// The first message of the conversation this one belongs to.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                thread: Option<MessageId>,
                /// The start of the message replied to, for showing "回复「…」".
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                reply_excerpt: Option<String>,
                /// Files sent with it.
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[cfg_attr(feature = "ts", ts(as = "Option<Vec<crate::Attachment>>", optional))]
                attachments: Vec<crate::Attachment>,
                /// Notices that rode along with it: they are in what
                /// the agent reads, after the person's words, but not in `text`.
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[cfg_attr(feature = "ts", ts(as = "Option<Vec<String>>", optional))]
                notices: Vec<String>,
                /// Why it waits, when `queued`; absent when it starts a turn at once.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                queued_reason: Option<QueuedReason>,
            },
            /// A steer was explicitly refused or its outcome is unknown (`reason`). Nothing is
            /// queued or automatically retried.
            #[serde(rename = "agent.input_refused")]
            AgentInputRefused {
                id: AgentId,
                message_id: MessageId,
                text: String,
                reason: QueuedReason,
                /// Who attempted the delivery. Absent in historical events.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                from: Option<MessageSource>,
            },
            /// A waiting message got new text (the hub's notification digest gathers news while
            /// the agent is busy).
            #[serde(rename = "agent.input_updated")]
            AgentInputUpdated {
                id: AgentId,
                message_id: MessageId,
                text: String,
            },
            /// The model or reasoning effort the agent runs on was switched; `None` is the plugin's
            /// default. The agent hears about it with its next message.
            #[serde(rename = "agent.model_changed")]
            AgentModelChanged {
                id: AgentId,
                model: Option<String>,
                effort: Option<String>,
                from_model: Option<String>,
                from_effort: Option<String>,
            },
            /// A queued message was taken back before its turn started.
            #[serde(rename = "agent.input_withdrawn")]
            AgentInputWithdrawn { id: AgentId, message_id: MessageId },
            /// A message went into the running turn instead of waiting for it to end.
            /// The event timestamp records the Hub accepting the driver's successful acknowledgement.
            #[serde(rename = "agent.steered")]
            AgentSteered {
                id: AgentId,
                message_id: MessageId,
                /// The input whose running turn accepted the steer. Absent in historical events.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                parent_message_id: Option<MessageId>,
                text: String,
                /// Who sent it; absent for a person.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                from: Option<MessageSource>,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[cfg_attr(feature = "ts", ts(as = "Option<Vec<crate::Attachment>>", optional))]
                attachments: Vec<crate::Attachment>,
            },
            /// The model has read a message from [`Self::AgentSteered`]. Its event timestamp
            /// records the read report. The steer identity links to its parent even if the read
            /// report precedes the acknowledgement.
            #[serde(rename = "agent.steer_read")]
            AgentSteerRead { id: AgentId, message_id: MessageId },
            #[serde(rename = "agent.turn_started")]
            AgentTurnStarted { id: AgentId, message_id: MessageId },
            /// Coalesced output text.
            #[serde(rename = "agent.output")]
            AgentOutput {
                id: AgentId,
                stream: OutputStream,
                text: String,
            },
            #[serde(rename = "agent.tool_call")]
            AgentToolCall {
                id: AgentId,
                tool_call_id: String,
                title: String,
                kind: Option<String>,
                status: ToolStatus,
            },
            #[serde(rename = "agent.tool_call_updated")]
            AgentToolCallUpdated {
                id: AgentId,
                tool_call_id: String,
                title: Option<String>,
                status: Option<ToolStatus>,
            },
            /// Coalesced output of a running tool call (e.g. a command's stdout).
            #[serde(rename = "agent.tool_output")]
            AgentToolOutput {
                id: AgentId,
                tool_call_id: String,
                text: String,
            },
            /// What a tool call did: command result, changed files, MCP arguments and result.
            #[serde(rename = "agent.tool_detail")]
            AgentToolDetail {
                id: AgentId,
                tool_call_id: String,
                detail: ToolDetail,
            },
            /// Durable Hub ownership and correlation for a physical session or a turn-scoped protocol connection.
            #[serde(rename = "agent.tool_session")]
            AgentToolSession {
                id: AgentId,
                session_instance_id: SessionInstanceId,
                vendor_session_id: Option<String>,
                message_id: Option<MessageId>,
            },
            /// An explicit driver prompt boundary binds a real vendor turn to a Hub message.
            #[serde(rename = "agent.tool_turn")]
            AgentToolTurn {
                id: AgentId,
                session_instance_id: SessionInstanceId,
                message_id: MessageId,
                vendor_turn_id: Option<String>,
            },
            /// One identity-matched observation, carrying only the Hub's settled lifecycle.
            #[serde(rename = "agent.tool_observed")]
            AgentToolObserved {
                id: AgentId,
                key: ToolCallKey,
                started: bool,
                title: Option<String>,
                kind: Option<String>,
                lifecycle: Option<ToolLifecycle>,
                output_delta: Option<String>,
                detail_snapshot: Option<ToolDetail>,
            },
            /// An unassignable observation or conflicting settlement. No display payload is copied.
            #[serde(rename = "agent.tool_orphan")]
            AgentToolOrphan {
                id: AgentId,
                session_instance_id: SessionInstanceId,
                vendor_session_id: Option<String>,
                vendor_turn_id: Option<String>,
                vendor_call_id: Option<String>,
                vendor_request_id: Option<String>,
                reason: ToolOrphanReason,
                lifecycle: Option<ToolLifecycle>,
            },
            /// Everything the current turn changed so far, as a unified diff; replaces the last one.
            #[serde(rename = "agent.turn_diff")]
            AgentTurnDiff {
                id: AgentId,
                diff: String,
                /// The turn it belongs to; absent for the running turn, else the last one that
                /// started.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                message_id: Option<MessageId>,
                /// Who worked it out; absent means the driver.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                source: Option<DiffSource>,
            },
            /// The agent asked before acting and was answered by the permission policy.
            #[serde(rename = "agent.permission")]
            AgentPermission {
                id: AgentId,
                kind: String,
                title: String,
                decision: PermissionDecision,
            },
            /// An authoritative resolution of one approval, independent of execution.
            #[serde(rename = "agent.approval_resolved")]
            AgentApprovalResolved {
                id: AgentId,
                key: ApprovalKey,
                kind: String,
                title: String,
                resolution: ApprovalResolution,
                link: Option<ProtocolToolCallLink>,
            },
            /// The observed vendor transport response, independent of resolution.
            #[serde(rename = "agent.approval_delivered")]
            AgentApprovalDelivered {
                id: AgentId,
                key: ApprovalKey,
                delivery: ApprovalDelivery,
                link: Option<ProtocolToolCallLink>,
            },
            /// The account quota as the agent saw it on its last model call.
            #[serde(rename = "agent.rate_limits")]
            AgentRateLimits { id: AgentId, limits: RateLimits },
            /// A problem worth showing that did not fail anything (e.g. a retried request).
            #[serde(rename = "agent.warning")]
            AgentWarning { id: AgentId, message: String },
            /// The agent compacted its own conversation context.
            #[serde(rename = "agent.compacted")]
            AgentCompacted { id: AgentId },
            #[serde(rename = "agent.turn_completed")]
            AgentTurnCompleted {
                id: AgentId,
                message_id: MessageId,
                stop_reason: StopReason,
            },
            /// The notices a message carries from now on: written when the hub marks them carried, before
            /// the message is delivered (round accounting reads them; `AgentInput.notices` is unchanged).
            #[serde(rename = "notice.carried")]
            NoticeCarried {
                id: AgentId,
                message_id: MessageId,
                notices: Vec<CarriedNotice>,
            },
            /// Historical observation without a request identity or typed execution evidence.
            #[serde(rename = "agent.tool_used")]
            AgentToolUsed { id: AgentId, tool: String, ok: bool },
            /// The authenticated MCP request, even when admission refuses it. A registered
            /// tool label can be saved; unknown route segments and arguments are excluded.
            #[serde(rename = "agent.mcp_request")]
            AgentMcpRequest {
                key: McpRequestKey,
                tool: Option<String>,
                lifecycle: ToolLifecycle,
            },
            /// The actual independently identified execution, durably started before dispatch.
            #[serde(rename = "agent.mcp_execution")]
            AgentMcpExecution {
                key: McpExecutionKey,
                tool: String,
                lifecycle: ToolLifecycle,
            },
            /// The HTTP caller stopped receiving the reply. This is not a tool cancellation.
            #[serde(rename = "agent.mcp_caller_disconnected")]
            AgentMcpCallerDisconnected { key: McpRequestKey },
            /// A prompt went to the agent as a file it reads, because it could not go on the command
            /// line (`argv::prompt_via_file`).
            #[serde(rename = "agent.prompt_via_file")]
            AgentPromptViaFile { id: AgentId },
            /// One agent turn, written when it ends: what started it and what joined it, what the
            /// turn used and whether it decided something.
            #[serde(rename = "agent.round")]
            AgentRound {
                id: AgentId,
                /// The message that started the turn, then any steered in during it.
                message_ids: Vec<MessageId>,
                sources: Vec<RoundSource>,
                notices: Vec<RoundNotice>,
                /// The turn's model usage: the growth of the session's cumulative counts. Null when
                /// the agent reported no usage during it. A request count the agent did not report
                /// is null inside.
                tokens: Option<TokenUsage>,
                /// The hub tools called, by name, each once.
                tools: Vec<String>,
                /// A tool that changes state (see `hub::rounds::decides`) succeeded.
                decided: bool,
                /// The prompt was handed over as a file this turn.
                prompt_via_file: bool,
            },
            #[serde(rename = "agent.usage")]
            AgentUsage {
                id: AgentId,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                used: u64,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                size: u64,
                cost_usd: Option<f64>,
                /// Cumulative token counts, when the agent reports them.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                tokens: Option<TokenUsage>,
            },
            #[serde(rename = "agent.context")]
            AgentContext {
                id: AgentId,
                parts: Vec<crate::ContextPart>,
            },
            #[serde(rename = "agent.error")]
            AgentError { id: AgentId, message: String },
            /// The agent's process ended without being asked to (it crashed, exited, or its runtime
            /// host was lost). `cause` is missing when the driver cannot tell.
            #[serde(rename = "agent.exited")]
            AgentExited {
                id: AgentId,
                cause: Option<ExitCause>,
                code: Option<i32>,
                message: String,
            },
            /// A new hub took over the agent's process, left running by the previous hub.
            #[serde(rename = "agent.adopted")]
            AgentAdopted {
                id: AgentId,
                /// The turn that was running and goes on.
                message_id: Option<MessageId>,
            },
            /// The agent's vendor session id, for joining with the vendor's usage logs.
            #[serde(rename = "agent.session_started")]
            AgentSessionStarted { id: AgentId, session_id: String },
            /// An agent asked the person something (`human_ask`) or told them something
            /// (`human_notify`); also the hub's own questions (budget).
            #[serde(rename = "human.asked")]
            HumanAsked { item: HumanItem },
            /// The person answered, or the default was taken (`item.status` says which).
            #[serde(rename = "human.answered")]
            HumanAnswered { item: HumanItem },
            /// A notice was read, or a question dropped.
            #[serde(rename = "human.dismissed")]
            HumanDismissed { id: String },
            /// The run's branch reached its base branch (or a pull request was opened).
            #[serde(rename = "run.landed")]
            RunLanded { id: RunId, landing: Landing },
            /// The run was deleted: its row, its tasks and its agents are gone.
            /// The event stays: the log only grows, and the trace outlives the run.
            #[serde(rename = "run.deleted")]
            RunDeleted { run_id: RunId },
            /// The reviewer a review round of the task went to. Its usage counts for the task from then.
            #[serde(rename = "task.reviewer")]
            TaskReviewer {
                run_id: RunId,
                id: TaskId,
                key: String,
                reviewer: AgentId,
            },
            /// How long the task's acceptance checks took in all (`task.checked` carries the results).
            #[serde(rename = "task.check_timed")]
            TaskCheckTimed {
                run_id: RunId,
                id: TaskId,
                key: String,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                duration_ms: u64,
            },
            /// Work sent back to its own worker went to a new model session of that same agent,
            /// because the context its session had in use (`context_tokens`, as last reported) was
            /// over `threshold`. A record only: nobody is woken for it.
            #[serde(rename = "task.rework_session")]
            TaskReworkSession {
                run_id: RunId,
                id: TaskId,
                key: String,
                agent: AgentId,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                context_tokens: u64,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                threshold: u64,
            },
            /// A teammate began a segment: a stretch of its own life spent on one task. It moved into the task's worktree, in a new CLI session
            /// (or its current conversation), and works there until the task ends. In the teammate's
            /// own event stream, so its page can show the stretches as chapters.
            #[serde(rename = "agent.segment_started")]
            AgentSegmentStarted {
                id: AgentId,
                run_id: RunId,
                task_id: TaskId,
                /// The task's key (`#key`).
                key: String,
                title: String,
                role: crate::claim::ClaimRole,
                /// The CLI session id of the segment, when the teammate carried its own conversation
                /// there or resumed the task's earlier session; `None` for a new session, whose id
                /// arrives with `agent.session_started`.
                #[serde(default)]
                session_id: Option<String>,
            },
            /// The teammate's segment on a task ended: it went home, with its own conversation back.
            /// `status` is how the task stood when it did (merged, failed, cancelled...).
            #[serde(rename = "agent.segment_ended")]
            AgentSegmentEnded {
                id: AgentId,
                run_id: RunId,
                task_id: TaskId,
                key: String,
                title: String,
                role: crate::claim::ClaimRole,
                status: TaskStatus,
                /// The CLI session the segment ended on, when it is known.
                #[serde(default)]
                session_id: Option<String>,
            },
            /// The worktrees' build output is over its soft budget after reclaiming what nothing uses. A warning, not an action: what is in use is never deleted for it.
            #[serde(rename = "hub.build_cache")]
            BuildCache {
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                used: u64,
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                limit: u64,
            },
            /// A shared note was written (`text`) or deleted (`None`).
            #[serde(rename = "note.written")]
            NoteWritten {
                scope: NoteScope,
                run_id: Option<RunId>,
                key: String,
                author: AgentId,
                text: Option<String>,
            },
            /// A reminder an agent set came due.
            #[serde(rename = "reminder.fired")]
            ReminderFired {
                owner: AgentId,
                reminder_id: String,
                note: String,
            },
            /// Something an agent watches happened.
            #[serde(rename = "watch.triggered")]
            WatchTriggered {
                owner: AgentId,
                watch_id: String,
                line: String,
            },
            /// A notice was recorded for an agent, with the class that decides whether it wakes
            /// them now. Replay and round accounting read this; delivery is a separate message.
            #[serde(rename = "notice.recorded")]
            NoticeRecorded {
                id: AgentId,
                topic: String,
                line: String,
                class: crate::NoticeClass,
            },
            #[serde(rename = "account.created")]
            AccountCreated { account: Account },
            #[serde(rename = "account.updated")]
            AccountUpdated { id: String },
            #[serde(rename = "account.removed")]
            AccountRemoved { id: String },
            #[serde(rename = "network.changed")]
            NetworkChanged,
            /// A login started with `POST /v1/accounts/{id}/login` finished.
            /// New quota figures for the account (from an agent's model call); re-read its status.
            #[serde(rename = "account.quota_updated")]
            AccountQuotaUpdated { id: String },
            #[serde(rename = "account.login_finished")]
            AccountLoginFinished {
                id: String,
                ok: bool,
                message: Option<String>,
            },
            /// A login is waiting for the human to open `url`.
            #[serde(rename = "account.login_pending")]
            AccountLoginPending { id: String, url: Option<String> },
        }
        after {
            /// A CLI install or upgrade started (`action`: `install` or `upgrade`), with the exact
            /// argv the hub is about to run. Only the description's commands
            /// are ever run: the request names a plugin and an action, never a command.
            #[serde(rename = "cli.install.started")]
            CliInstallStarted {
                plugin: String,
                action: String,
                argv: Vec<String>,
                /// Where the description that says how came from.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                described_by: Option<String>,
            },
            /// One line its output produced; `dropped` counts the lines past the cap that are not
            /// sent, so a chatty installer cannot flood the stream.
            #[serde(rename = "cli.install.output")]
            CliInstallOutput {
                plugin: String,
                action: String,
                line: String,
                #[serde(default)]
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                dropped: u64,
            },
            /// It ended. `ok` is what the lookup after it found, not the exit code alone: a command
            /// that succeeded but left no CLI behind is a failure, and `reason` says why.
            #[serde(rename = "cli.install.finished")]
            CliInstallFinished {
                plugin: String,
                action: String,
                ok: bool,
                code: Option<i32>,
                #[serde(default)]
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                duration_ms: u64,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[cfg_attr(feature = "ts", ts(optional))]
                reason: Option<String>,
                /// Lines past the cap that were dropped.
                #[serde(default)]
                #[cfg_attr(feature = "ts", ts(type = "number"))]
                dropped: u64,
            },
            /// A plugin's CLI changed in a way clients should re-read (`GET /v1/plugins`), after an
            /// install or an upgrade and the lookup that followed it.
            #[serde(rename = "plugin.changed")]
            PluginChanged { name: String },
            /// An agent asked the built-in browser for something: the GUI claims
            /// the request, does it in a tab and answers it on
            /// `POST /v1/browser/requests/{id}/result`.
            #[serde(rename = "browser.request")]
            BrowserRequest {
                /// The request id the claim and result routes name.
                id: String,
                /// The tool, e.g. `browser_snapshot`.
                tool: String,
                /// The tool's input, as the agent passed it.
                input: serde_json::Value,
                agent: BrowserAgent,
            },
            /// A browser request ended, answered or not (a timeout answers nothing). The answer
            /// itself is not carried: only the call that waited for it has it.
            #[serde(rename = "browser.request_done")]
            BrowserRequestDone {
                id: String,
                /// `false` for a failure, and for a request nobody claimed in time.
                ok: bool,
            },
        }
    }
}
