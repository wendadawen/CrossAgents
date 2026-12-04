//! Metadata accessors (`type_name`, `run_id`, `agent_id`) on [`EventKind`].

use crate::event::EventKind;
use crate::ids::{AgentId, RunId};

// The exhaustive wire-name match also classifies every variant. The activity list
// used by storage and protocol generation is emitted from its active arms.
macro_rules! event_types {
    (
        activity { $( $activity:ident => $active_name:literal, )* }
        other { $( $other:pat => $other_name:literal, )* }
    ) => {
        /// Persisted session interactions and turn progress that advance conversation activity.
        /// Roster/settings changes, process lifecycle, usage and derived accounting are excluded.
        pub const CONVERSATION_ACTIVITY_TYPES: &'static [&'static str] = &[$($active_name),*];

        /// The wire name, identical to the serialized `type` field.
        pub fn type_name(&self) -> &'static str {
            match self {
                $( Self::$activity { .. } => $active_name, )*
                $( $other => $other_name, )*
            }
        }
    };
}

impl EventKind {
    event_types! {
        activity {
            AgentInput => "agent.input",
            AgentInputUpdated => "agent.input_updated",
            AgentInputWithdrawn => "agent.input_withdrawn",
            AgentSteered => "agent.steered",
            AgentSteerRead => "agent.steer_read",
            AgentTurnStarted => "agent.turn_started",
            AgentOutput => "agent.output",
            AgentToolCall => "agent.tool_call",
            AgentToolCallUpdated => "agent.tool_call_updated",
            AgentToolOutput => "agent.tool_output",
            AgentToolDetail => "agent.tool_detail",
            AgentToolObserved => "agent.tool_observed",
            AgentTurnDiff => "agent.turn_diff",
            AgentPermission => "agent.permission",
            AgentApprovalResolved => "agent.approval_resolved",
            AgentApprovalDelivered => "agent.approval_delivered",
            AgentCompacted => "agent.compacted",
            AgentTurnCompleted => "agent.turn_completed",
            AgentToolUsed => "agent.tool_used",
            AgentMcpRequest => "agent.mcp_request",
            AgentMcpExecution => "agent.mcp_execution",
        }
        other {
            Self::AgentMcpCallerDisconnected { .. } => "agent.mcp_caller_disconnected",
            Self::DeviceCreated { .. } => "device.created",
            Self::DeviceRevoked { .. } => "device.revoked",
            Self::DeviceUpdated { .. } => "device.updated",
            Self::HubChanged { .. } => "hub.changed",
            Self::HubStarted { .. } => "hub.started",
            Self::HubStopping => "hub.stopping",
            Self::AgentCreated { .. } => "agent.created",
            Self::AgentUpdated { .. } => "agent.updated",
            Self::AgentRemoved { .. } => "agent.removed",
            Self::AgentStatusChanged { .. } => "agent.status_changed",
            Self::AgentDeliveryChanged { .. } => "agent.delivery_changed",
            Self::AgentInputRefused { .. } => "agent.input_refused",
            Self::AgentModelChanged { .. } => "agent.model_changed",
            Self::ReminderFired { .. } => "reminder.fired",
            Self::HumanAsked { .. } => "human.asked",
            Self::NoteWritten { .. } => "note.written",
            Self::HumanAnswered { .. } => "human.answered",
            Self::HumanDismissed { .. } => "human.dismissed",
            Self::TaskReviewer { .. } => "task.reviewer",
            Self::TaskCheckTimed { .. } => "task.check_timed",
            Self::TaskReworkSession { .. } => "task.rework_session",
            Self::BuildCache { .. } => "hub.build_cache",
            Self::RunLanded { .. } => "run.landed",
            Self::RunDeleted { .. } => "run.deleted",
            Self::WatchTriggered { .. } => "watch.triggered",
            Self::NoticeRecorded { .. } => "notice.recorded",
            Self::AgentToolSession { .. } => "agent.tool_session",
            Self::AgentToolTurn { .. } => "agent.tool_turn",
            Self::AgentToolOrphan { .. } => "agent.tool_orphan",
            Self::AgentRateLimits { .. } => "agent.rate_limits",
            Self::AgentWarning { .. } => "agent.warning",
            Self::NoticeCarried { .. } => "notice.carried",
            Self::AgentPromptViaFile { .. } => "agent.prompt_via_file",
            Self::AgentRound { .. } => "agent.round",
            Self::AgentUsage { .. } => "agent.usage",
            Self::AgentContext { .. } => "agent.context",
            Self::AgentError { .. } => "agent.error",
            Self::AgentExited { .. } => "agent.exited",
            Self::AgentAdopted { .. } => "agent.adopted",
            Self::AgentSessionStarted { .. } => "agent.session_started",
            Self::AgentSegmentStarted { .. } => "agent.segment_started",
            Self::AgentSegmentEnded { .. } => "agent.segment_ended",
            Self::AccountCreated { .. } => "account.created",
            Self::AccountUpdated { .. } => "account.updated",
            Self::AccountRemoved { .. } => "account.removed",
            Self::NetworkChanged => "network.changed",
            Self::AccountQuotaUpdated { .. } => "account.quota_updated",
            Self::AccountLoginFinished { .. } => "account.login_finished",
            Self::AccountLoginPending { .. } => "account.login_pending",
            Self::WorkCreated { .. } => "work.created",
            Self::WorkUpdated { .. } => "work.updated",
            Self::RunCreated { .. } => "run.created",
            Self::RunContinuationChanged { .. } => "run.continuation_changed",
            Self::RunStatusChanged { .. } => "run.status_changed",
            Self::RunPlanSubmitted { .. } => "run.plan_submitted",
            Self::TaskStatusChanged { .. } => "task.status_changed",
            Self::TaskChecked { .. } => "task.checked",
            Self::TaskProgress { .. } => "task.progress",
            Self::TaskRerouted { .. } => "task.rerouted",
            Self::TaskRouted { .. } => "task.routed",
            Self::TaskHandedOff { .. } => "task.handed_off",
            Self::TaskCommand { .. } => "task.command",
            Self::CliInstallStarted { .. } => "cli.install.started",
            Self::CliInstallOutput { .. } => "cli.install.output",
            Self::CliInstallFinished { .. } => "cli.install.finished",
            Self::PluginChanged { .. } => "plugin.changed",
            Self::BrowserRequest { .. } => "browser.request",
            Self::BrowserRequestDone { .. } => "browser.request_done",
        }
    }

    /// The run this event is about, if any.
    pub fn run_id(&self) -> Option<RunId> {
        match self {
            Self::RunCreated { run } => Some(run.id),
            Self::RunContinuationChanged { id, .. }
            | Self::RunStatusChanged { id, .. }
            | Self::RunPlanSubmitted { id, .. }
            | Self::RunLanded { id, .. } => Some(*id),
            Self::RunDeleted { run_id } => Some(*run_id),
            Self::NoteWritten { run_id, .. } => *run_id,
            Self::HumanAsked { item } | Self::HumanAnswered { item } => item.run_id,
            Self::TaskStatusChanged { run_id, .. }
            | Self::TaskChecked { run_id, .. }
            | Self::TaskProgress { run_id, .. }
            | Self::TaskRerouted { run_id, .. }
            | Self::TaskRouted { run_id, .. }
            | Self::TaskHandedOff { run_id, .. }
            | Self::TaskReviewer { run_id, .. }
            | Self::TaskCheckTimed { run_id, .. }
            | Self::TaskReworkSession { run_id, .. }
            | Self::AgentSegmentStarted { run_id, .. }
            | Self::AgentSegmentEnded { run_id, .. }
            | Self::TaskCommand { run_id, .. } => Some(*run_id),
            _ => None,
        }
    }

    /// The agent this event is about, if any.
    pub fn agent_id(&self) -> Option<AgentId> {
        match self {
            Self::DeviceCreated { .. }
            | Self::DeviceRevoked { .. }
            | Self::DeviceUpdated { .. }
            | Self::HubChanged { .. }
            | Self::HubStarted { .. }
            | Self::HubStopping
            | Self::WorkCreated { .. }
            | Self::WorkUpdated { .. }
            | Self::RunCreated { .. }
            | Self::RunContinuationChanged { .. }
            | Self::RunStatusChanged { .. }
            | Self::RunPlanSubmitted { .. }
            | Self::TaskChecked { .. }
            | Self::TaskProgress { .. }
            | Self::TaskRouted { .. }
            | Self::TaskCheckTimed { .. }
            | Self::AccountCreated { .. }
            | Self::AccountUpdated { .. }
            | Self::AccountRemoved { .. }
            | Self::NetworkChanged
            | Self::AccountQuotaUpdated { .. }
            | Self::HumanDismissed { .. }
            | Self::BuildCache { .. }
            | Self::RunLanded { .. }
            | Self::RunDeleted { .. }
            | Self::AccountLoginFinished { .. }
            | Self::AccountLoginPending { .. }
            | Self::CliInstallStarted { .. }
            | Self::CliInstallOutput { .. }
            | Self::CliInstallFinished { .. }
            | Self::PluginChanged { .. }
            | Self::BrowserRequest { .. }
            | Self::BrowserRequestDone { .. } => None,
            Self::AgentSessionStarted { id, .. } => Some(*id),
            Self::AgentSegmentStarted { id, .. } | Self::AgentSegmentEnded { id, .. } => Some(*id),
            Self::TaskReviewer { reviewer, .. } => Some(*reviewer),
            Self::TaskReworkSession { agent, .. } => Some(*agent),
            Self::ReminderFired { owner, .. } | Self::WatchTriggered { owner, .. } => Some(*owner),
            Self::NoticeRecorded { id, .. } => Some(*id),
            Self::NoteWritten { author, .. } => Some(*author),
            Self::HumanAsked { item } | Self::HumanAnswered { item } => Some(item.from),
            Self::TaskStatusChanged { assignee, .. } => *assignee,
            Self::TaskCommand { by, .. } => Some(*by),
            Self::TaskRerouted { to, .. } => Some(*to),
            Self::TaskHandedOff { handoff, .. } => Some(handoff.to),
            Self::AgentCreated { agent } | Self::AgentUpdated { agent } => Some(agent.id),
            Self::AgentRemoved { id, .. }
            | Self::AgentStatusChanged { id, .. }
            | Self::AgentDeliveryChanged { id, .. }
            | Self::AgentInput { id, .. }
            | Self::AgentInputRefused { id, .. }
            | Self::AgentInputWithdrawn { id, .. }
            | Self::AgentSteered { id, .. }
            | Self::AgentSteerRead { id, .. }
            | Self::AgentInputUpdated { id, .. }
            | Self::AgentModelChanged { id, .. }
            | Self::AgentTurnStarted { id, .. }
            | Self::AgentOutput { id, .. }
            | Self::AgentToolCall { id, .. }
            | Self::AgentToolCallUpdated { id, .. }
            | Self::AgentToolOutput { id, .. }
            | Self::AgentToolDetail { id, .. }
            | Self::AgentToolObserved { id, .. }
            | Self::AgentToolOrphan { id, .. }
            | Self::AgentToolSession { id, .. }
            | Self::AgentToolTurn { id, .. }
            | Self::AgentTurnDiff { id, .. }
            | Self::AgentPermission { id, .. }
            | Self::AgentApprovalResolved { id, .. }
            | Self::AgentApprovalDelivered { id, .. }
            | Self::AgentRateLimits { id, .. }
            | Self::AgentWarning { id, .. }
            | Self::AgentCompacted { id }
            | Self::AgentTurnCompleted { id, .. }
            | Self::NoticeCarried { id, .. }
            | Self::AgentToolUsed { id, .. }
            | Self::AgentPromptViaFile { id, .. }
            | Self::AgentRound { id, .. }
            | Self::AgentUsage { id, .. }
            | Self::AgentContext { id, .. }
            | Self::AgentExited { id, .. }
            | Self::AgentAdopted { id, .. }
            | Self::AgentError { id, .. } => Some(*id),
            Self::AgentMcpRequest { key, .. } | Self::AgentMcpCallerDisconnected { key } => {
                Some(key.agent_id)
            }
            Self::AgentMcpExecution { key, .. } => Some(key.request.agent_id),
        }
    }

    /// True for shared run/handoff lifecycle events whose `agent_id` is absent or names another
    /// participant, so per-agent timeline folds still receive them in exact `seq` order.
    pub(crate) fn is_timeline_shared(&self) -> bool {
        matches!(
            self,
            Self::RunCreated { .. } | Self::RunStatusChanged { .. } | Self::TaskHandedOff { .. }
        )
    }
}
