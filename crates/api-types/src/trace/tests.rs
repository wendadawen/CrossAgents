use chrono::{Duration, Utc};
use crossagents_core::exec::{
    Completion, ExecutionOutcome, ExecutionPhase, ExecutionReceipt, NotStartedReason, RootExit,
    TreeDisposition,
};
use crossagents_core::tool_lifecycle::{
    McpRequestKey, ToolCallKey, ToolLifecycle, ToolOutcome, UnknownEvidence,
};
use crossagents_core::{
    AgentId, CheckResult, EVENT_SCHEMA_VERSION, Event, EventKind, HumanItem, HumanItemKind,
    MessageId, RunId, StopReason, TaskId, TaskStatus, TokenUsage, ToolDetail, ToolStatus,
};

use super::Tracer;
use crate::{CommandTraceEvidence, LaneMarkKind};

struct Script {
    events: Vec<Event>,
    at: chrono::DateTime<Utc>,
}

impl Script {
    fn push(&mut self, kind: EventKind) {
        self.at += Duration::seconds(1);
        self.events.push(Event {
            seq: self.events.len() as u64 + 1,
            id: uuid::Uuid::now_v7(),
            ts: self.at,
            schema: EVENT_SCHEMA_VERSION,
            kind,
        });
    }
}

#[test]
fn actual_mcp_receipt_stays_with_its_admission_lane_and_keeps_disconnect_independent() {
    use crossagents_core::exec::ExecutionId;
    use crossagents_core::tool_lifecycle::{McpExecutionKey, McpRequestId, SuccessEvidence};
    let (run, original_task, next_task, agent) =
        (RunId::new(), TaskId::new(), TaskId::new(), AgentId::new());
    let key = McpRequestKey {
        agent_id: agent,
        session_instance_id: None,
        request_id: McpRequestId::new(),
    };
    let execution = McpExecutionKey {
        request: key.clone(),
        execution_id: ExecutionId::new(),
    };
    let mut s = Script {
        events: vec![],
        at: Utc::now(),
    };
    let assign = |id, name: &str| EventKind::TaskStatusChanged {
        run_id: run,
        id,
        key: name.into(),
        from: TaskStatus::Pending,
        to: TaskStatus::Running,
        assignee: Some(agent),
    };
    s.push(assign(original_task, "a"));
    s.push(EventKind::AgentToolUsed {
        id: agent,
        tool: "legacy".into(),
        ok: true,
    });
    s.push(EventKind::AgentMcpRequest {
        key: key.clone(),
        tool: Some("whoami".into()),
        lifecycle: ToolLifecycle::Pending,
    });
    s.push(EventKind::AgentMcpExecution {
        key: execution.clone(),
        tool: "whoami".into(),
        lifecycle: ToolLifecycle::Running,
    });
    s.push(assign(next_task, "b"));
    s.push(EventKind::AgentMcpCallerDisconnected { key: key.clone() });
    let confirmed = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::McpResult,
        },
    };
    s.push(EventKind::AgentMcpExecution {
        key: execution.clone(),
        tool: "whoami".into(),
        lifecycle: confirmed,
    });
    let unknown = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Unknown {
            evidence: UnknownEvidence::McpTransportLost,
        },
    };
    s.push(EventKind::AgentMcpRequest {
        key,
        tool: Some("whoami".into()),
        lifecycle: unknown,
    });
    let mut tracer = Tracer::new(run);
    for event in &s.events {
        tracer.push(event);
    }
    let trace = tracer.finish();
    let requests = &trace.tasks[0].lane.mcp_requests;
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].lifecycle,
        ToolLifecycle::Terminal {
            outcome: ToolOutcome::Unknown {
                evidence: UnknownEvidence::LegacyMissingEvidence
            }
        }
    );
    assert!(requests[0].key.is_none() && requests[0].execution.is_none());
    assert_eq!(requests[1].lifecycle, unknown);
    assert!(requests[1].caller_disconnected);
    let trace_execution = requests[1].execution.as_ref().unwrap();
    assert_eq!(trace_execution.key, execution);
    assert_eq!(trace_execution.lifecycle, confirmed);
    assert!(trace.tasks[1].lane.mcp_requests.is_empty());
    assert!(trace.tasks.iter().all(|task| task.lane.commands.is_empty()));
}

#[test]
fn folds_a_task_with_its_turns_commands_checks_and_spend() {
    let (run, task, worker, other) =
        (RunId::new(), TaskId::new(), AgentId::new(), AgentId::new());
    let mut s = Script {
        events: Vec::new(),
        at: Utc::now(),
    };
    let turn = MessageId::new();
    s.push(EventKind::TaskStatusChanged {
        run_id: run,
        id: task,
        key: "a".into(),
        from: TaskStatus::Pending,
        to: TaskStatus::Running,
        assignee: Some(worker),
    });
    s.push(EventKind::AgentTurnStarted {
        id: worker,
        message_id: turn,
    });
    s.push(EventKind::AgentToolCall {
        id: worker,
        tool_call_id: "t1".into(),
        title: "cargo test".into(),
        kind: Some("execute".into()),
        status: ToolStatus::InProgress,
    });
    s.push(EventKind::AgentToolDetail {
        id: worker,
        tool_call_id: "t1".into(),
        detail: ToolDetail {
            command: Some("cargo test -p auth".into()),
            exit_code: Some(101),
            duration_ms: Some(9000),
            output: Some("test result: FAILED. 2 failed".into()),
            ..ToolDetail::default()
        },
    });
    let usage = |total: u64, usd: f64| EventKind::AgentUsage {
        id: worker,
        used: 0,
        size: 0,
        cost_usd: Some(usd),
        tokens: Some(TokenUsage {
            total,
            ..TokenUsage::default()
        }),
    };
    s.push(usage(1000, 0.10));
    s.push(usage(3000, 0.30));
    s.push(EventKind::AgentTurnCompleted {
        id: worker,
        message_id: turn,
        stop_reason: StopReason::EndTurn,
    });
    // Another agent's events are not this run's.
    s.push(EventKind::AgentTurnStarted {
        id: other,
        message_id: MessageId::new(),
    });
    s.push(EventKind::TaskChecked {
        run_id: run,
        id: task,
        key: "a".into(),
        expected_commands: vec!["cargo test".into()],
        checks: vec![CheckResult::new(
            "cargo test".into(),
            ExecutionReceipt::new(ExecutionOutcome::Started {
                pid: None,
                root: RootExit::Exited { code: 101 },
                tree: TreeDisposition::Empty,
                completion: Completion::Finished,
            }),
            String::new(),
        )],
    });

    s.push(EventKind::TaskHandedOff {
        run_id: run,
        handoff: crossagents_core::Handoff {
            id: crossagents_core::HandoffId::new(),
            run_id: run,
            task_id: task,
            task_key: "a".into(),
            kind: crossagents_core::HandoffKind::Reassign,
            from: Some(worker),
            from_name: Some("rex".into()),
            to: other,
            to_name: "w-abc123-a".into(),
            template: Some("ada".into()),
            reason: None,
            goal: "g".into(),
            files: vec!["a.rs".into()],
            summary: None,
            decisions: Vec::new(),
            open_questions: Vec::new(),
            context_tokens: None,
            fresh: true,
            outcome: None,
            at: Utc::now(),
        },
    });

    let mut tracer = Tracer::new(run);
    for e in &s.events {
        tracer.push(e);
    }
    let trace = tracer.finish();
    assert_eq!(trace.tasks.len(), 1);
    let a = &trace.tasks[0];
    assert_eq!(a.key, "a");
    // Each handoff is a node of the task; its new worker joins the task's lane.
    assert_eq!(a.handoffs.len(), 1);
    assert_eq!(a.handoffs[0].files, ["a.rs"]);
    assert_eq!(a.lane.agents, [worker, other]);

    assert_eq!(a.lane.turns.len(), 1);
    assert_eq!(a.lane.turns[0].stop_reason, Some(StopReason::EndTurn));
    let cmd = &a.lane.commands[0];
    assert_eq!(
        (cmd.command.as_str(), cmd.evidence.exit_code()),
        ("cargo test -p auth", None)
    );
    assert_eq!(
        cmd.evidence,
        CommandTraceEvidence::Unknown { checker: false }
    );
    assert!(cmd.output_tail.as_deref().unwrap().contains("FAILED"));
    assert_eq!(a.lane.spent.tokens, 3000);
    assert!((trace.spent.cost_usd - 0.30).abs() < 1e-9);
    // The historical vendor detail does not establish a local execution outcome.
    assert_eq!(
        a.first_failure.as_deref(),
        Some("acceptance check did not pass: `cargo test` (exited 101)")
    );
}

#[test]
fn command_trace_retains_receipts_and_does_not_infer_legacy_exits() {
    let (run, task, by) = (RunId::new(), TaskId::new(), AgentId::new());
    let mut s = Script {
        events: Vec::new(),
        at: Utc::now(),
    };
    let receipts = [
        ExecutionReceipt::new(ExecutionOutcome::NotStarted {
            phase: ExecutionPhase::Acquire,
            reason: NotStartedReason::LockTimeout,
        }),
        ExecutionReceipt::new(ExecutionOutcome::Started {
            pid: None,
            root: RootExit::Exited { code: 75 },
            tree: TreeDisposition::Empty,
            completion: Completion::Finished,
        }),
    ];
    for receipt in &receipts {
        s.push(EventKind::TaskCommand {
            run_id: run,
            id: task,
            key: "a".into(),
            by,
            command: "check".into(),
            execution_id: Some(receipt.id),
            outcome: receipt.outcome,
            duration_ms: 50,
        });
    }
    let mut old = serde_json::to_value(s.events.last().unwrap()).unwrap();
    let data = old["data"].as_object_mut().unwrap();
    data.remove("execution_id");
    data.remove("outcome");
    data.insert("exit_code".into(), 75.into());
    s.events.push(serde_json::from_value(old.clone()).unwrap());
    let mut partial = old.clone();
    partial["data"]["execution_id"] = serde_json::to_value(receipts[0].id).unwrap();
    s.events.push(serde_json::from_value(partial).unwrap());
    old["data"]["outcome"] = serde_json::to_value(receipts[1].outcome).unwrap();
    s.events.push(serde_json::from_value(old).unwrap());
    let mut tracer = Tracer::new(run);
    for event in &s.events {
        tracer.push(event);
    }
    let trace = tracer.finish();
    let commands = &trace.tasks[0].lane.commands;
    for (command, receipt) in commands.iter().zip(&receipts) {
        assert_eq!(
            command.evidence,
            CommandTraceEvidence::LocalExecutor {
                execution_id: receipt.id,
                outcome: receipt.outcome,
            }
        );
    }
    assert_eq!(commands[0].evidence.exit_code(), None);
    assert_eq!(commands[1].evidence.exit_code(), Some(75));
    assert_eq!(commands.len(), 5);
    for command in &commands[2..] {
        assert_eq!(
            command.evidence,
            CommandTraceEvidence::Unknown { checker: true }
        );
        assert_eq!(command.evidence.exit_code(), None);
        assert!(command.evidence.checker_problem().is_some());
    }
    for command in commands {
        let wire = serde_json::to_value(command).unwrap();
        for field in [
            "exit_code",
            "passed",
            "execution_id",
            "outcome",
            "tool_call_key",
            "tool_lifecycle",
            "checker",
        ] {
            assert!(wire.get(field).is_none(), "obsolete field {field}");
        }
    }
}

#[test]
fn vendor_commands_use_only_explicit_keyed_lifecycle_evidence() {
    use crossagents_core::driver::DriverKind;
    use crossagents_core::tool_lifecycle::{
        FailureEvidence, SessionInstanceId, SuccessEvidence,
    };
    let (run, task, next, worker) =
        (RunId::new(), TaskId::new(), TaskId::new(), AgentId::new());
    let mut s = Script {
        events: vec![],
        at: Utc::now(),
    };
    let assign = |id, key: &str| EventKind::TaskStatusChanged {
        run_id: run,
        id,
        key: key.into(),
        from: TaskStatus::Pending,
        to: TaskStatus::Running,
        assignee: Some(worker),
    };
    let first = ToolCallKey {
        agent_id: worker,
        session_instance_id: SessionInstanceId::new(),
        message_id: MessageId::new(),
        vendor_call_id: "reused".into(),
    };
    let second = ToolCallKey {
        message_id: MessageId::new(),
        ..first.clone()
    };
    let started = |key: &ToolCallKey| EventKind::AgentToolObserved {
        id: worker,
        key: key.clone(),
        started: true,
        title: Some("echo result".into()),
        kind: Some("execute".into()),
        lifecycle: Some(ToolLifecycle::Running),
        output_delta: None,
        detail_snapshot: None,
    };
    let observe = |key: &ToolCallKey, lifecycle, output: &str| EventKind::AgentToolObserved {
        id: worker,
        key: key.clone(),
        started: false,
        title: None,
        kind: None,
        lifecycle: Some(lifecycle),
        output_delta: Some(output.into()),
        detail_snapshot: None,
    };
    let success = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::VendorExitZero {
                driver: DriverKind::CodexNative,
            },
        },
    };
    let failure = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Failed {
            evidence: FailureEvidence::VendorExit {
                driver: DriverKind::CodexNative,
                code: std::num::NonZeroI32::new(7).unwrap(),
            },
        },
    };
    s.push(assign(task, "first"));
    s.push(EventKind::AgentTurnStarted {
        id: worker,
        message_id: first.message_id,
    });
    s.push(started(&first));
    s.push(observe(&first, ToolLifecycle::Running, "first "));
    s.push(assign(next, "next"));
    s.push(EventKind::AgentTurnStarted {
        id: worker,
        message_id: second.message_id,
    });
    s.push(started(&second));
    s.push(observe(&second, failure, "second"));
    s.push(observe(&first, success, "done"));
    s.push(observe(&first, failure, "conflicting result"));

    let mut tracer = Tracer::new(run);
    for event in s.events {
        let persisted: Event =
            serde_json::from_value(serde_json::to_value(event).unwrap()).unwrap();
        tracer.push(&persisted);
    }
    let trace = tracer.finish();
    for (lane, key, lifecycle, exit, output) in [
        (&trace.tasks[0].lane, first, success, 0, "first done"),
        (&trace.tasks[1].lane, second, failure, 7, "second"),
    ] {
        assert_eq!(lane.commands.len(), 1);
        let cmd = &lane.commands[0];
        assert_eq!(
            cmd.evidence,
            CommandTraceEvidence::VendorTool { key, lifecycle }
        );
        assert_eq!(cmd.evidence.exit_code(), Some(exit));
        assert_eq!(cmd.output_tail.as_deref(), Some(output));
        assert!(cmd.evidence.checker_problem().is_none());
        assert!(lane.mcp_requests.is_empty());
    }
    assert!(trace.tasks.iter().all(|task| task.first_failure.is_none()));
}

#[test]
fn check_trace_requires_actual_outcomes_and_full_command_coverage() {
    let (run, task) = (RunId::new(), TaskId::new());
    let mut s = Script {
        events: Vec::new(),
        at: Utc::now(),
    };
    let check = CheckResult::new(
        "one".into(),
        ExecutionReceipt::new(ExecutionOutcome::Started {
            pid: None,
            root: RootExit::Exited { code: 0 },
            tree: TreeDisposition::Empty,
            completion: Completion::Finished,
        }),
        String::new(),
    );
    for expected_commands in [vec!["one".into()], vec!["one".into(), "two".into()]] {
        s.push(EventKind::TaskChecked {
            run_id: run,
            id: task,
            key: "a".into(),
            expected_commands,
            checks: vec![check.clone()],
        });
    }
    let mut old = serde_json::to_value(&s.events[0]).unwrap();
    let data = old["data"].as_object_mut().unwrap();
    data.remove("expected_commands");
    data.insert("passed".into(), true.into());
    data.insert(
        "checks".into(),
        serde_json::json!([{
            "command": "one", "passed": true, "exit_code": 0, "output": ""
        }]),
    );
    s.events.push(serde_json::from_value(old).unwrap());
    let mut tracer = Tracer::new(run);
    for event in &s.events {
        tracer.push(event);
    }
    let trace = tracer.finish();
    let checks = &trace.tasks[0].checks;
    assert!(checks[0].passed());
    assert!(!checks[1].passed());
    assert!(!checks[2].passed());
    assert_eq!(checks[2].checks[0].outcome, ExecutionOutcome::default());
    for check in checks {
        let wire = serde_json::to_value(check).unwrap();
        assert!(wire.get("passed").is_none());
    }
}

/// Every dispatch says which accounts were weighed, best first, and why (§2.8): the
/// trace keeps the order so `run trace` can explain the choice after the fact.
#[test]
fn a_dispatch_keeps_the_account_order_and_why() {
    let (run, task, worker) = (RunId::new(), TaskId::new(), AgentId::new());
    let mut s = Script {
        events: Vec::new(),
        at: Utc::now(),
    };
    s.push(EventKind::TaskStatusChanged {
        run_id: run,
        id: task,
        key: "a".into(),
        from: TaskStatus::Pending,
        to: TaskStatus::Running,
        assignee: Some(worker),
    });
    s.push(EventKind::TaskRouted {
        run_id: run,
        id: task,
        key: "a".into(),
        account: Some("codex-b".into()),
        candidates: vec![
            crossagents_core::AccountCandidate {
                account: "codex-b".into(),
                reason:
                    "its five_hour window resets first: used first so its quota is not lost"
                        .into(),
            },
            crossagents_core::AccountCandidate {
                account: "codex-a".into(),
                reason: "it failed (its limit is reached): last resort, not dropped".into(),
            },
        ],
    });

    let mut tracer = Tracer::new(run);
    for e in &s.events {
        tracer.push(e);
    }
    let trace = tracer.finish();
    let dispatch = &trace.tasks[0].dispatches[0];
    assert_eq!(dispatch.account.as_deref(), Some("codex-b"));
    let ranked: Vec<&str> = dispatch
        .candidates
        .iter()
        .map(|c| c.account.as_str())
        .collect();
    assert_eq!(ranked, ["codex-b", "codex-a"]);
    assert!(dispatch.candidates[0].reason.contains("resets first"));
    assert!(dispatch.candidates[1].reason.contains("last resort"));
}

/// The swimlane's nodes: each status change, a model switch, a compaction (a sharp drop
/// of the context in use), a question to the person and its answer, and the landing.
#[test]
fn keeps_the_swimlane_nodes() {
    let (run, task, worker) = (RunId::new(), TaskId::new(), AgentId::new());
    let mut s = Script {
        events: Vec::new(),
        at: Utc::now(),
    };
    s.push(EventKind::TaskStatusChanged {
        run_id: run,
        id: task,
        key: "a".into(),
        from: TaskStatus::Pending,
        to: TaskStatus::Running,
        assignee: Some(worker),
    });
    let usage = |used: u64| EventKind::AgentUsage {
        id: worker,
        used,
        size: 200_000,
        cost_usd: None,
        tokens: None,
    };
    s.push(usage(150_000));
    s.push(usage(170_000));
    s.push(usage(40_000));
    s.push(usage(45_000));
    s.push(EventKind::AgentModelChanged {
        id: worker,
        model: Some("opus".into()),
        effort: Some("high".into()),
        from_model: Some("sonnet".into()),
        from_effort: None,
    });
    let item = |status, answer: Option<&str>| HumanItem {
        id: "q1".into(),
        kind: HumanItemKind::Question,
        from: worker,
        run_id: Some(run),
        task_id: Some(task),
        text: "用哪个库？".into(),
        detail: None,
        options: Vec::new(),
        default: None,
        timeout_at: None,
        status,
        answer: answer.map(Into::into),
        answered_at: None,
        action: None,
        created_at: Utc::now(),
    };
    s.push(EventKind::HumanAsked {
        item: item(crossagents_core::HumanItemStatus::Open, None),
    });
    s.push(EventKind::HumanAnswered {
        item: item(crossagents_core::HumanItemStatus::Answered, Some("serde")),
    });
    s.push(EventKind::TaskStatusChanged {
        run_id: run,
        id: task,
        key: "a".into(),
        from: TaskStatus::Running,
        to: TaskStatus::Verifying,
        assignee: Some(worker),
    });
    s.push(EventKind::RunLanded {
        id: run,
        landing: crossagents_core::Landing {
            mode: crossagents_core::LandMode::Squash,
            by: "person".into(),
            reference: "abc123".into(),
            at: Utc::now(),
        },
    });

    let mut tracer = Tracer::new(run);
    for e in &s.events {
        tracer.push(e);
    }
    let trace = tracer.finish();
    let a = &trace.tasks[0];
    let steps: Vec<_> = a.statuses.iter().map(|st| (st.from, st.to)).collect();
    assert_eq!(
        steps,
        [
            (TaskStatus::Pending, TaskStatus::Running),
            (TaskStatus::Running, TaskStatus::Verifying)
        ]
    );
    let marks: Vec<_> = a
        .lane
        .marks
        .iter()
        .map(|m| (m.kind, m.text.clone().unwrap_or_default()))
        .collect();
    assert_eq!(
        marks,
        [
            (LaneMarkKind::Compacted, "170k → 40k".to_owned()),
            (
                LaneMarkKind::ModelChanged,
                "sonnet → opus (high)".to_owned()
            ),
            (LaneMarkKind::Asked, "用哪个库？".to_owned()),
            (LaneMarkKind::Answered, "serde".to_owned()),
        ]
    );
    assert_eq!(trace.landed.map(|l| l.reference).as_deref(), Some("abc123"));
}
