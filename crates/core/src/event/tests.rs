use std::path::PathBuf;

use chrono::Utc;
use uuid::Uuid;

use super::*;
use crate::account::Account;
use crate::claim::ClaimRole;
use crate::driver::{
    OutputStream, PermissionDecision, RateLimits, StopReason, ToolDetail, ToolStatus,
};
use crate::handoff::{Handoff, HandoffKind};
use crate::human::{HumanItem, HumanItemKind, HumanItemStatus};
use crate::ids::{AgentId, HandoffId, MessageId, RunId, TaskId, WorkId};
use crate::model::{
    Agent, AgentStatus, ContinuationState, Health, LandMode, Landing, NameSource, Run, RunConfig,
    RunMode, RunStatus, Work,
};
use crate::note::NoteScope;
use crate::state::TaskStatus;
use crate::tool_lifecycle::{
    ApprovalDelivery, ApprovalDenialReason, ApprovalKey, ApprovalRequestId, ApprovalResolution,
    DeliveryEvidence, McpExecutionKey, McpRequestId, McpRequestKey, SessionInstanceId, ToolCallKey, ToolLifecycle,
};
use crate::{Device, DeviceLevel, NoticeClass};

const VARIANT_COUNT: usize = 90;

fn sample_agent(id: AgentId) -> Agent {
    let now = Utc::now();
    Agent {
        id,
        name: "alice".into(),
        name_source: NameSource::Chosen,
        plugin: "claude".into(),
        driver: None,
        model: None,
        home: PathBuf::from("/tmp/alice"),
        cwd: PathBuf::from("/tmp/alice"),
        config: serde_json::Value::Null,
        status: AgentStatus::Stopped,
        created_at: now,
        updated_at: now,
        topic: None,
        archived_at: None,
    }
}

fn sample_device() -> Device {
    Device {
        id: "dev-1".into(),
        name: "laptop".into(),
        level: DeviceLevel::Write,
        created_at: Utc::now(),
        last_seen_at: None,
        os: None,
    }
}

fn sample_human_item(from: AgentId) -> HumanItem {
    HumanItem {
        id: "h-1".into(),
        kind: HumanItemKind::Question,
        from,
        run_id: None,
        task_id: None,
        text: "Proceed?".into(),
        detail: None,
        options: vec![],
        default: None,
        timeout_at: None,
        status: HumanItemStatus::Open,
        answer: None,
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    }
}

fn sample_run(run_id: RunId, agent_id: AgentId) -> Run {
    let now = Utc::now();
    Run {
        origin_chat_id: None,
        work_id: None,
        continuation: None,
        id: run_id,
        title: "run".into(),
        request: "do it".into(),
        planner: agent_id,
        status: RunStatus::Running,
        config: RunConfig {
            worker: agent_id,
            reviewer: None,
            auto_approve: false,
            max_attempts: 3,
            team: vec![],
            policy: Default::default(),
        },
        repo: PathBuf::from("/tmp/repo"),
        base_branch: "main".into(),
        branch: "crossagents/run".into(),
        mode: RunMode::worktree(),
        note: None,
        plan: vec![],
        lead_note: None,
        landed: None,
        summary: None,
        checks: vec![],
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        checks_expected: None,
        delivery: None,
        pending_since: None,
        created_at: now,
        updated_at: now,
    }
}

/// Exhaustive index per `EventKind` variant so adding a variant without updating this test
/// fails compilation.
fn variant_index(kind: &EventKind) -> usize {
    match kind {
        EventKind::DeviceCreated { .. } => 0,
        EventKind::DeviceRevoked { .. } => 1,
        EventKind::DeviceUpdated { .. } => 2,
        EventKind::HubChanged { .. } => 3,
        EventKind::HubStarted { .. } => 4,
        EventKind::HubStopping => 5,
        EventKind::AgentCreated { .. } => 6,
        EventKind::AgentUpdated { .. } => 7,
        EventKind::AgentRemoved { .. } => 8,
        EventKind::AgentStatusChanged { .. } => 9,
        EventKind::AgentDeliveryChanged { .. } => 10,
        EventKind::AgentInput { .. } => 11,
        EventKind::AgentInputRefused { .. } => 12,
        EventKind::AgentInputUpdated { .. } => 13,
        EventKind::AgentModelChanged { .. } => 14,
        EventKind::AgentInputWithdrawn { .. } => 15,
        EventKind::AgentSteered { .. } => 16,
        EventKind::AgentSteerRead { .. } => 17,
        EventKind::AgentTurnStarted { .. } => 18,
        EventKind::AgentOutput { .. } => 19,
        EventKind::AgentToolCall { .. } => 20,
        EventKind::AgentToolCallUpdated { .. } => 21,
        EventKind::AgentToolOutput { .. } => 22,
        EventKind::AgentToolDetail { .. } => 23,
        EventKind::AgentTurnDiff { .. } => 24,
        EventKind::AgentPermission { .. } => 25,
        EventKind::AgentRateLimits { .. } => 26,
        EventKind::AgentWarning { .. } => 27,
        EventKind::AgentCompacted { .. } => 28,
        EventKind::AgentTurnCompleted { .. } => 29,
        EventKind::NoticeCarried { .. } => 30,
        EventKind::AgentToolUsed { .. } => 31,
        EventKind::AgentPromptViaFile { .. } => 32,
        EventKind::AgentRound { .. } => 33,
        EventKind::AgentUsage { .. } => 34,
        EventKind::AgentContext { .. } => 35,
        EventKind::AgentError { .. } => 36,
        EventKind::AgentExited { .. } => 37,
        EventKind::AgentAdopted { .. } => 38,
        EventKind::AgentSessionStarted { .. } => 39,
        EventKind::HumanAsked { .. } => 40,
        EventKind::HumanAnswered { .. } => 41,
        EventKind::HumanDismissed { .. } => 42,
        EventKind::RunLanded { .. } => 43,
        EventKind::RunDeleted { .. } => 44,
        EventKind::TaskReviewer { .. } => 45,
        EventKind::TaskCheckTimed { .. } => 46,
        EventKind::TaskReworkSession { .. } => 47,
        EventKind::AgentSegmentStarted { .. } => 48,
        EventKind::AgentSegmentEnded { .. } => 49,
        EventKind::BuildCache { .. } => 50,
        EventKind::NoteWritten { .. } => 51,
        EventKind::ReminderFired { .. } => 52,
        EventKind::WatchTriggered { .. } => 53,
        EventKind::NoticeRecorded { .. } => 54,
        EventKind::AccountCreated { .. } => 55,
        EventKind::AccountUpdated { .. } => 56,
        EventKind::AccountRemoved { .. } => 57,
        EventKind::NetworkChanged => 58,
        EventKind::AccountQuotaUpdated { .. } => 59,
        EventKind::AccountLoginFinished { .. } => 60,
        EventKind::AccountLoginPending { .. } => 61,
        EventKind::WorkCreated { .. } => 62,
        EventKind::WorkUpdated { .. } => 63,
        EventKind::RunCreated { .. } => 64,
        EventKind::RunContinuationChanged { .. } => 65,
        EventKind::RunStatusChanged { .. } => 66,
        EventKind::RunPlanSubmitted { .. } => 67,
        EventKind::TaskStatusChanged { .. } => 68,
        EventKind::TaskProgress { .. } => 69,
        EventKind::TaskRerouted { .. } => 70,
        EventKind::TaskRouted { .. } => 71,
        EventKind::TaskHandedOff { .. } => 72,
        EventKind::TaskCommand { .. } => 73,
        EventKind::TaskChecked { .. } => 74,
        EventKind::CliInstallStarted { .. } => 75,
        EventKind::CliInstallOutput { .. } => 76,
        EventKind::CliInstallFinished { .. } => 77,
        EventKind::PluginChanged { .. } => 78,
        EventKind::BrowserRequest { .. } => 79,
        EventKind::BrowserRequestDone { .. } => 80,
        EventKind::AgentToolSession { .. } => 81,
        EventKind::AgentToolTurn { .. } => 82,
        EventKind::AgentToolObserved { .. } => 83,
        EventKind::AgentToolOrphan { .. } => 84,
        EventKind::AgentApprovalResolved { .. } => 85,
        EventKind::AgentApprovalDelivered { .. } => 86,
        EventKind::AgentMcpRequest { .. } => 87,
        EventKind::AgentMcpExecution { .. } => 88,
        EventKind::AgentMcpCallerDisconnected { .. } => 89,
    }
}

fn all_event_kinds() -> Vec<EventKind> {
    let now = Utc::now();
    let id = AgentId::new();
    let message_id = MessageId::new();
    let approval = ApprovalKey {
        agent_id: id,
        session_instance_id: SessionInstanceId::new(),
        message_id: Some(message_id),
        request_id: ApprovalRequestId::new(),
    };
    let session_instance_id = SessionInstanceId::new();
    let mcp_request = McpRequestKey { agent_id: id, session_instance_id: Some(session_instance_id), request_id: McpRequestId::new() };
    let run_id = RunId::new();
    let task_id = TaskId::new();
    let work_id = WorkId::new();
    let agent = sample_agent(id);
    let device = sample_device();
    let item = sample_human_item(id);
    let run = sample_run(run_id, id);
    let account = Account {
        api: None,
        egress: None,
        proxy: None,
        id: "acct".into(),
        provider: "claude".into(),
        label: "Acct".into(),
        home: PathBuf::from("/tmp/acct"),
        created_at: now,
    };
    let work = Work {
        id: work_id,
        title: "Work".into(),
        repo: PathBuf::from("/tmp/repo"),
        lead: id,
        team: vec![id],
        team_permission: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
    };

    vec![
        EventKind::DeviceCreated { device: device.clone() },
        EventKind::DeviceRevoked { device: device.clone() },
        EventKind::DeviceUpdated { device },
        EventKind::HubChanged { id: "hub-1".into() },
        EventKind::HubStarted { version: "0".into() },
        EventKind::HubStopping,
        EventKind::AgentCreated { agent: agent.clone() },
        EventKind::AgentUpdated { agent },
        EventKind::AgentRemoved { id, name: "alice".into() },
        EventKind::AgentStatusChanged {
            id,
            from: AgentStatus::Stopped,
            to: AgentStatus::Idle,
        },
        EventKind::AgentDeliveryChanged {
            id,
            delivery: DeliveryStatus::default(),
            pending: Some(Vec::new()),
        },
        EventKind::AgentInput {
            id,
            message_id,
            text: "hi".into(),
            queued: false,
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: vec![],
            notices: vec![],
            queued_reason: None,
        },
        EventKind::AgentInputRefused {
            id,
            message_id,
            text: "hi".into(),
            reason: QueuedReason::NoActiveTurn,
            from: None,
        },
        EventKind::AgentInputUpdated { id, message_id, text: "hi2".into() },
        EventKind::AgentModelChanged {
            id,
            model: Some("sonnet".into()),
            effort: None,
            from_model: None,
            from_effort: None,
        },
        EventKind::AgentInputWithdrawn { id, message_id },
        EventKind::AgentSteered {
            id,
            message_id,
            parent_message_id: Some(MessageId::new()),
            text: "steer".into(),
            from: None,
            attachments: vec![],
        },
        EventKind::AgentSteerRead { id, message_id },
        EventKind::AgentTurnStarted { id, message_id },
        EventKind::AgentOutput {
            id,
            stream: OutputStream::Text,
            text: "out".into(),
        },
        EventKind::AgentToolCall {
            id,
            tool_call_id: "tc-1".into(),
            title: "run".into(),
            kind: None,
            status: ToolStatus::Pending,
        },
        EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: "tc-1".into(),
            title: None,
            status: Some(ToolStatus::Completed),
        },
        EventKind::AgentToolOutput {
            id,
            tool_call_id: "tc-1".into(),
            text: "ok".into(),
        },
        EventKind::AgentToolDetail {
            id,
            tool_call_id: "tc-1".into(),
            detail: ToolDetail::default(),
        },
        EventKind::AgentToolSession {
            id,
            session_instance_id,
            vendor_session_id: Some("session".into()),
            message_id: None,
        },
        EventKind::AgentToolTurn {
            id,
            session_instance_id,
            message_id,
            vendor_turn_id: Some("turn".into()),
        },
        EventKind::AgentToolObserved {
            id,
            key: ToolCallKey {
                agent_id: id,
                session_instance_id,
                message_id,
                vendor_call_id: "tc-1".into(),
            },
            started: true,
            title: Some("run".into()),
            kind: Some("execute".into()),
            lifecycle: Some(ToolLifecycle::Pending),
            output_delta: None,
            detail_snapshot: None,
        },
        EventKind::AgentToolOrphan {
            id,
            session_instance_id,
            vendor_session_id: Some("session".into()),
            vendor_turn_id: Some("turn".into()),
            vendor_request_id: None,
            vendor_call_id: Some("missing".into()),
            reason: ToolOrphanReason::MissingStart,
            lifecycle: None,
        },
        EventKind::AgentTurnDiff {
            id,
            diff: String::new(),
            message_id: None,
            source: None,
        },
        EventKind::AgentPermission {
            id,
            kind: "command".into(),
            title: "ls".into(),
            decision: PermissionDecision::Allow,
        },
        EventKind::AgentApprovalResolved {
            id,
            key: approval.clone(),
            kind: "command".into(),
            title: "ls".into(),
            resolution: ApprovalResolution::Denied {
                reason: ApprovalDenialReason::Human,
            },
            link: None,
        },
        EventKind::AgentApprovalDelivered {
            id,
            key: approval,
            delivery: ApprovalDelivery {
                action: PermissionDecision::Deny,
                evidence: DeliveryEvidence::Written,
            },
            link: None,
        },
        EventKind::AgentRateLimits {
            id,
            limits: RateLimits::default(),
        },
        EventKind::AgentWarning { id, message: "warn".into() },
        EventKind::AgentCompacted { id },
        EventKind::AgentTurnCompleted {
            id,
            message_id,
            stop_reason: StopReason::EndTurn,
        },
        EventKind::NoticeCarried {
            id,
            message_id,
            notices: vec![CarriedNotice {
                line: "check".into(),
                class: NoticeClass::Batch,
                topic: "t".into(),
            }],
        },
        EventKind::AgentToolUsed {
            id,
            tool: "task_complete".into(),
            ok: true,
        },
        EventKind::AgentMcpRequest { key: mcp_request.clone(), tool: Some("whoami".into()), lifecycle: ToolLifecycle::Pending },
        EventKind::AgentMcpExecution { key: McpExecutionKey { request: mcp_request.clone(), execution_id: crate::exec::ExecutionId::new() }, tool: "whoami".into(), lifecycle: ToolLifecycle::Running },
        EventKind::AgentMcpCallerDisconnected { key: mcp_request },
        EventKind::AgentPromptViaFile { id },
        EventKind::AgentRound {
            id,
            message_ids: vec![],
            sources: vec![RoundSource::Reminder],
            notices: vec![RoundNotice {
                line: "check".into(),
                class: NoticeClass::Decide,
            }],
            tokens: None,
            tools: vec![],
            decided: false,
            prompt_via_file: false,
        },
        EventKind::AgentUsage {
            id,
            used: 10,
            size: 100,
            cost_usd: None,
            tokens: None,
        },
        EventKind::AgentContext { id, parts: vec![] },
        EventKind::AgentError { id, message: "err".into() },
        EventKind::AgentExited {
            id,
            cause: None,
            code: Some(0),
            message: "done".into(),
        },
        EventKind::AgentAdopted { id, message_id: None },
        EventKind::AgentSessionStarted {
            id,
            session_id: "s-1".into(),
        },
        EventKind::HumanAsked { item: item.clone() },
        EventKind::HumanAnswered { item },
        EventKind::HumanDismissed { id: "h-1".into() },
        EventKind::RunLanded {
            id: run_id,
            landing: Landing {
                mode: LandMode::Merge,
                by: "alice".into(),
                reference: "abc".into(),
                at: now,
            },
        },
        EventKind::RunDeleted { run_id },
        EventKind::TaskReviewer {
            run_id,
            id: task_id,
            key: "a".into(),
            reviewer: id,
        },
        EventKind::TaskCheckTimed {
            run_id,
            id: task_id,
            key: "a".into(),
            duration_ms: 42,
        },
        EventKind::TaskReworkSession {
            run_id,
            id: task_id,
            key: "a".into(),
            agent: id,
            context_tokens: 280_000,
            threshold: 150_000,
        },
        EventKind::AgentSegmentStarted {
            id,
            run_id,
            task_id,
            key: "a".into(),
            title: "Task A".into(),
            role: ClaimRole::Worker,
            session_id: None,
        },
        EventKind::AgentSegmentEnded {
            id,
            run_id,
            task_id,
            key: "a".into(),
            title: "Task A".into(),
            role: ClaimRole::Worker,
            status: TaskStatus::Merged,
            session_id: None,
        },
        EventKind::BuildCache { used: 10, limit: 20 },
        EventKind::NoteWritten {
            scope: NoteScope::Team,
            run_id: None,
            key: "k".into(),
            author: id,
            text: Some("v".into()),
        },
        EventKind::ReminderFired {
            owner: id,
            reminder_id: "r-1".into(),
            note: "ping".into(),
        },
        EventKind::WatchTriggered {
            owner: id,
            watch_id: "w-1".into(),
            line: "done".into(),
        },
        EventKind::NoticeRecorded {
            id,
            topic: "t".into(),
            line: "l".into(),
            class: NoticeClass::Silent,
        },
        EventKind::AccountCreated { account },
        EventKind::AccountUpdated { id: "acct".into() },
        EventKind::AccountRemoved { id: "acct".into() },
        EventKind::NetworkChanged,
        EventKind::AccountQuotaUpdated { id: "acct".into() },
        EventKind::AccountLoginFinished {
            id: "acct".into(),
            ok: true,
            message: None,
        },
        EventKind::AccountLoginPending {
            id: "acct".into(),
            url: None,
        },
        EventKind::WorkCreated { work: work.clone() },
        EventKind::WorkUpdated { work },
        EventKind::RunCreated { run: Box::new(run) },
        EventKind::RunContinuationChanged {
            id: run_id,
            state: ContinuationState {
                owner: id,
                phase: "wait".into(),
                next_step: "check".into(),
                attempts: 0,
                next_at: None,
                last_attempt_at: None,
                delivery_error: None,
                exhausted_notified: false,
                delivery_error_notified: false,
                health: Health::default(),
            },
        },
        EventKind::RunStatusChanged {
            id: run_id,
            from: RunStatus::Running,
            to: RunStatus::Completed,
            note: None,
        },
        EventKind::RunPlanSubmitted {
            id: run_id,
            tasks: vec!["a".into()],
        },
        EventKind::TaskStatusChanged {
            run_id,
            id: task_id,
            key: "a".into(),
            from: TaskStatus::Pending,
            to: TaskStatus::Running,
            assignee: Some(id),
        },
        EventKind::TaskProgress {
            run_id,
            id: task_id,
            key: "a".into(),
            text: "50%".into(),
        },
        EventKind::TaskRerouted {
            run_id,
            id: task_id,
            key: "a".into(),
            to: id,
            reason: "quota".into(),
        },
        EventKind::TaskRouted {
            run_id,
            id: task_id,
            key: "a".into(),
            account: None,
            candidates: vec![],
        },
        EventKind::TaskHandedOff {
            run_id,
            handoff: Handoff {
                id: HandoffId::new(),
                run_id,
                task_id,
                task_key: "a".into(),
                kind: HandoffKind::Assign,
                from: None,
                from_name: None,
                to: id,
                to_name: "alice".into(),
                template: None,
                reason: None,
                goal: "goal".into(),
                files: vec![],
                summary: None,
                decisions: vec![],
                open_questions: vec![],
                context_tokens: None,
                fresh: true,
                outcome: None,
                at: now,
            },
        },
        EventKind::TaskCommand {
            run_id,
            id: task_id,
            key: "a".into(),
            by: id,
            command: "echo".into(),
            execution_id: Some(crate::exec::ExecutionId::new()),
            outcome: crate::exec::ExecutionOutcome::Started {
                pid: None,
                root: crate::exec::RootExit::Exited { code: 0 },
                tree: crate::exec::TreeDisposition::Empty,
                completion: crate::exec::Completion::Finished,
            },
            duration_ms: 1,
        },
        EventKind::TaskChecked {
            run_id,
            id: task_id,
            key: "a".into(),
            expected_commands: vec![],
            checks: vec![],
        },
        EventKind::CliInstallStarted {
            plugin: "claude".into(),
            action: "install".into(),
            argv: vec!["npm".into()],
            described_by: None,
        },
        EventKind::CliInstallOutput {
            plugin: "claude".into(),
            action: "install".into(),
            line: "ok".into(),
            dropped: 0,
        },
        EventKind::CliInstallFinished {
            plugin: "claude".into(),
            action: "install".into(),
            ok: true,
            code: Some(0),
            duration_ms: 10,
            reason: None,
            dropped: 0,
        },
        EventKind::PluginChanged { name: "claude".into() },
        EventKind::BrowserRequest {
            id: "br-1".into(),
            tool: "browser_snapshot".into(),
            input: serde_json::json!({}),
            agent: BrowserAgent {
                id,
                name: "alice".into(),
            },
        },
        EventKind::BrowserRequestDone {
            id: "br-1".into(),
            ok: true,
        },
    ]
}

#[test]
fn serializes_flat_with_type_and_data() {
    let event = Event {
        seq: 7,
        id: Uuid::now_v7(),
        ts: Utc::now(),
        schema: EVENT_SCHEMA_VERSION,
        kind: EventKind::AgentRemoved {
            id: AgentId::new(),
            name: "alice".into(),
        },
    };
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["type"], "agent.removed");
    assert_eq!(value["data"]["name"], "alice");
    assert_eq!(value["seq"], 7);
    assert_eq!(serde_json::from_value::<Event>(value).unwrap(), event);
}

#[test]
fn type_name_matches_serde() {
    let mut seen = [false; VARIANT_COUNT];
    for kind in all_event_kinds() {
        let idx = variant_index(&kind);
        assert!(!seen[idx], "duplicate variant in all_event_kinds: {}", kind.type_name());
        seen[idx] = true;
        let value = serde_json::to_value(&kind).unwrap();
        assert_eq!(value["type"], kind.type_name());
        assert_eq!(serde_json::from_value::<EventKind>(value).unwrap(), kind);
    }
    assert!(seen.iter().all(|&ok| ok), "missing EventKind variant coverage");
}

#[test]
fn run_id_covers_every_run_and_task_variant() {
    fn expected_run_id(kind: &EventKind) -> Option<RunId> {
        match kind {
            EventKind::RunCreated { run } => Some(run.id),
            EventKind::RunContinuationChanged { id, .. }
            | EventKind::RunStatusChanged { id, .. }
            | EventKind::RunPlanSubmitted { id, .. }
            | EventKind::RunLanded { id, .. } => Some(*id),
            EventKind::RunDeleted { run_id } => Some(*run_id),
            EventKind::NoteWritten { run_id, .. } => *run_id,
            EventKind::HumanAsked { item } | EventKind::HumanAnswered { item } => item.run_id,
            EventKind::TaskStatusChanged { run_id, .. }
            | EventKind::TaskChecked { run_id, .. }
            | EventKind::TaskProgress { run_id, .. }
            | EventKind::TaskRerouted { run_id, .. }
            | EventKind::TaskRouted { run_id, .. }
            | EventKind::TaskHandedOff { run_id, .. }
            | EventKind::TaskReviewer { run_id, .. }
            | EventKind::TaskCheckTimed { run_id, .. }
            | EventKind::TaskReworkSession { run_id, .. }
            | EventKind::AgentSegmentStarted { run_id, .. }
            | EventKind::AgentSegmentEnded { run_id, .. }
            | EventKind::TaskCommand { run_id, .. } => Some(*run_id),
            _ => None,
        }
    }

    for kind in all_event_kinds() {
        assert_eq!(
            kind.run_id(),
            expected_run_id(&kind),
            "run_id mismatch for {}",
            kind.type_name()
        );
    }

    let run = RunId::new();
    let task = TaskId::new();
    let agent = AgentId::new();
    assert_eq!(
        EventKind::TaskReviewer {
            run_id: run,
            id: task,
            key: "a".into(),
            reviewer: agent,
        }
        .run_id(),
        Some(run)
    );
    assert_eq!(
        EventKind::TaskCheckTimed {
            run_id: run,
            id: task,
            key: "a".into(),
            duration_ms: 10,
        }
        .run_id(),
        Some(run)
    );
}

#[test]
fn a_historical_steer_has_no_invented_parent() {
    let id = AgentId::new();
    let message_id = MessageId::new();
    let event: EventKind = serde_json::from_value(serde_json::json!({
        "type": "agent.steered", "data": { "id": id, "message_id": message_id, "text": "old" }
    }))
    .unwrap();
    assert!(matches!(
        event,
        EventKind::AgentSteered {
            parent_message_id: None,
            ..
        }
    ));
}

#[test]
fn delivery_events_preserve_real_order_and_historical_unknown_order() {
    let id = AgentId::new();
    let first = MessageId::new();
    let second = MessageId::new();
    let old = serde_json::json!({
        "type": "agent.delivery_changed",
        "data": { "id": id, "delivery": { "state": "turn", "queued": 2 } }
    });
    let historical: EventKind = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(&historical, EventKind::AgentDeliveryChanged { pending: None, .. }));
    assert_eq!(serde_json::to_value(historical).unwrap(), old);
    for pending in [vec![second, first], Vec::new()] {
        let event = EventKind::AgentDeliveryChanged {
            id,
            delivery: DeliveryStatus { state: DeliveryState::Turn, queued: pending.len() },
            pending: Some(pending.clone()),
        };
        let wire = serde_json::to_value(event).unwrap();
        assert_eq!(wire["data"]["pending"], serde_json::json!(&pending));
        assert!(matches!(serde_json::from_value::<EventKind>(wire).unwrap(),
            EventKind::AgentDeliveryChanged { pending: Some(ids), delivery, .. }
            if ids == pending && delivery.queued == pending.len() && delivery.state == DeliveryState::Turn));
    }
}
