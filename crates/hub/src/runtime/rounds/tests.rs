use crossagents_core::{AgentId, CarriedNotice, MessageId, NoticeClass, RunId, StopReason};

use super::*;
use crossagents_core::exec::ExecutionId;
use crossagents_core::tool_lifecycle::{
    McpRequestId, McpRequestKey, RefusalEvidence, SuccessEvidence,
};

fn mcp_session(id: AgentId, instance: SessionInstanceId) -> EventKind {
    EventKind::AgentToolSession {
        id,
        session_instance_id: instance,
        vendor_session_id: None,
        message_id: None,
    }
}

fn mcp_key(id: AgentId, instance: SessionInstanceId) -> McpExecutionKey {
    McpExecutionKey {
        request: McpRequestKey {
            agent_id: id,
            session_instance_id: Some(instance),
            request_id: McpRequestId::new(),
        },
        execution_id: ExecutionId::new(),
    }
}

fn mcp(key: &McpExecutionKey, tool: &str, lifecycle: ToolLifecycle) -> EventKind {
    EventKind::AgentMcpExecution {
        key: key.clone(),
        tool: tool.into(),
        lifecycle,
    }
}

fn succeeded() -> ToolLifecycle {
    ToolLifecycle::Terminal {
        outcome: ToolOutcome::Succeeded {
            evidence: SuccessEvidence::McpResult,
        },
    }
}

fn usage(input: u64, output: u64, requests: Option<u64>) -> TokenUsage {
    TokenUsage {
        input,
        cached_input: input / 2,
        cache_write_input: 1,
        output,
        reasoning_output: 0,
        total: input + output,
        requests,
    }
}

fn carried(
    id: AgentId,
    message: MessageId,
    topic: &str,
    line: &str,
    class: NoticeClass,
) -> EventKind {
    EventKind::NoticeCarried {
        id,
        message_id: message,
        notices: vec![CarriedNotice {
            line: line.into(),
            class,
            topic: topic.into(),
        }],
    }
}

fn input(id: AgentId, message: MessageId, from: Option<MessageSource>) -> EventKind {
    EventKind::AgentInput {
        id,
        message_id: message,
        text: "go".into(),
        queued: false,
        from,
        reply_to: None,
        thread: None,
        reply_excerpt: None,
        attachments: vec![],
        notices: vec![],
        queued_reason: None,
    }
}

fn started(id: AgentId, message: MessageId) -> EventKind {
    EventKind::AgentTurnStarted {
        id,
        message_id: message,
    }
}

fn completed(id: AgentId, message: MessageId) -> EventKind {
    EventKind::AgentTurnCompleted {
        id,
        message_id: message,
        stop_reason: StopReason::EndTurn,
    }
}

fn session_started(id: AgentId) -> EventKind {
    EventKind::AgentStatusChanged {
        id,
        from: AgentStatus::Idle,
        to: AgentStatus::Starting,
    }
}

fn usage_event(id: AgentId, tokens: TokenUsage) -> EventKind {
    EventKind::AgentUsage {
        id,
        used: 0,
        size: 0,
        cost_usd: None,
        tokens: Some(tokens),
    }
}

/// Feeds `kinds` and returns the rounds they end.
fn run(rounds: &mut Rounds, kinds: Vec<EventKind>) -> Vec<EventKind> {
    kinds.iter().filter_map(|k| rounds.observe(k)).collect()
}

fn tokens_of(kind: &EventKind) -> Option<TokenUsage> {
    match kind {
        EventKind::AgentRound { tokens, .. } => tokens.clone(),
        _ => panic!("a round"),
    }
}

#[test]
fn reads_do_not_decide_and_changes_do() {
    for read in [
        "task_list",
        "task_get",
        "workspace_read",
        "workspace_diff",
        "usage_get",
        "note_read",
        "note_list",
        "agent_list",
        "whoami",
        "watch_list",
        "task_progress",
        "ext__tool",
        "workspace_run",
        "checks_run",
    ] {
        assert!(!decides(read), "{read} is not a decision");
    }
    for change in [
        "agent_send",
        "human_ask",
        "plan_submit",
        "run_land",
        "task_complete",
        "note_write",
        "branch_sync",
    ] {
        assert!(decides(change), "{change} decides");
    }
}

#[test]
fn a_turn_collects_its_message_notices_tools_and_usage() {
    let id = AgentId::new();
    let message = MessageId::new();
    let run_id = RunId::new();
    let instance = SessionInstanceId::new();
    let read = mcp_key(id, instance);
    let change = mcp_key(id, instance);
    let repeated = mcp_key(id, instance);
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            session_started(id),
            mcp_session(id, instance),
            usage_event(id, usage(100, 20, Some(2))),
            carried(
                id,
                message,
                "progress",
                "task t1 ready",
                NoticeClass::Unblock,
            ),
            // The same notice twice counts once.
            carried(
                id,
                message,
                "progress",
                "task t1 ready",
                NoticeClass::Unblock,
            ),
            input(
                id,
                message,
                Some(MessageSource::Orchestrator {
                    run_id,
                    task_id: None,
                }),
            ),
            started(id, message),
            EventKind::AgentPromptViaFile { id },
            mcp(&read, "workspace_read", ToolLifecycle::Running),
            mcp(&read, "workspace_read", succeeded()),
            mcp(&change, "task_complete", ToolLifecycle::Running),
            mcp(&change, "task_complete", succeeded()),
            mcp(&repeated, "task_complete", ToolLifecycle::Running),
            mcp(&repeated, "task_complete", succeeded()),
            usage_event(id, usage(160, 35, Some(5))),
            completed(id, message),
        ],
    );
    assert_eq!(ended.len(), 1);
    let EventKind::AgentRound {
        id: round_id,
        message_ids,
        sources,
        notices,
        tokens,
        tools,
        decided,
        prompt_via_file,
    } = ended[0].clone()
    else {
        panic!("a round")
    };
    assert_eq!(round_id, id);
    assert_eq!(message_ids, vec![message]);
    assert_eq!(
        sources,
        vec![RoundSource::Orchestrator {
            run_id,
            task_id: None
        }]
    );
    assert_eq!(
        notices,
        vec![RoundNotice {
            line: "task t1 ready".into(),
            class: NoticeClass::Unblock,
        }]
    );
    // The reading before the turn (100 in, 20 out, 2 requests) is its baseline: the turn used
    // what the session counted after it.
    let tokens = tokens.expect("usage was reported during the turn");
    assert_eq!(tokens.input, 60);
    assert_eq!(tokens.output, 15);
    assert_eq!(tokens.requests, Some(3));
    assert_eq!(tools, vec!["workspace_read", "task_complete"]);
    assert!(decided);
    assert!(prompt_via_file);
}

#[test]
fn consecutive_turns_report_their_own_growth() {
    let id = AgentId::new();
    let (first, second) = (MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            session_started(id),
            started(id, first),
            usage_event(id, usage(100, 10, Some(1))),
            completed(id, first),
            started(id, second),
            usage_event(id, usage(160, 25, Some(3))),
            completed(id, second),
        ],
    );
    let (a, b) = (tokens_of(&ended[0]).unwrap(), tokens_of(&ended[1]).unwrap());
    assert_eq!((a.input, a.output, a.requests), (100, 10, Some(1)));
    assert_eq!((b.input, b.output, b.requests), (60, 15, Some(2)));
}

#[test]
fn a_new_session_counts_from_zero_and_a_turn_without_usage_reports_none() {
    let id = AgentId::new();
    let (first, second, third) = (MessageId::new(), MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            session_started(id),
            started(id, first),
            usage_event(id, usage(500, 50, Some(5))),
            completed(id, first),
            // A new session: its counts start again, from zero.
            session_started(id),
            started(id, second),
            usage_event(id, usage(30, 3, Some(1))),
            completed(id, second),
            started(id, third),
            completed(id, third),
        ],
    );
    assert_eq!(ended.len(), 3);
    let a = tokens_of(&ended[0]).unwrap();
    assert_eq!((a.input, a.output, a.requests), (500, 50, Some(5)));
    let b = tokens_of(&ended[1]).unwrap();
    assert_eq!((b.input, b.output, b.requests), (30, 3, Some(1)));
    assert!(tokens_of(&ended[2]).is_none(), "no usage was reported");
}

#[test]
fn without_a_baseline_the_first_turn_reports_none_and_the_next_grows() {
    // A hub that took over an agent never saw its session start: its counts have no
    // baseline, so the first turn cannot say what it used.
    let id = AgentId::new();
    let (first, second) = (MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            started(id, first),
            usage_event(id, usage(250, 40, Some(3))),
            completed(id, first),
            started(id, second),
            usage_event(id, usage(300, 45, Some(4))),
            completed(id, second),
        ],
    );
    assert!(
        tokens_of(&ended[0]).is_none(),
        "no baseline: null, not the session's total"
    );
    let next = tokens_of(&ended[1]).unwrap();
    assert_eq!((next.input, next.output, next.requests), (50, 5, Some(1)));
}

#[test]
fn a_count_that_fell_means_a_new_session_and_its_reading_is_all_growth() {
    let id = AgentId::new();
    let (first, second) = (MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            session_started(id),
            started(id, first),
            usage_event(id, usage(250, 40, Some(3))),
            completed(id, first),
            // Reset without a status change the hub saw: the counts fell.
            started(id, second),
            usage_event(id, usage(40, 4, None)),
            completed(id, second),
        ],
    );
    let restarted = tokens_of(&ended[1]).unwrap();
    assert_eq!((restarted.input, restarted.output), (40, 4));
    assert_eq!(restarted.requests, None);
}

#[test]
fn a_reminder_or_watch_notice_is_a_reminder_source_and_other_notices_are_not() {
    let id = AgentId::new();
    let (reminded, plain, aside) = (MessageId::new(), MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            carried(
                id,
                reminded,
                "reminder:r1",
                "Reminder (r1): check",
                NoticeClass::Decide,
            ),
            input(id, reminded, Some(MessageSource::Notice)),
            started(id, reminded),
            completed(id, reminded),
            carried(id, plain, "progress", "task t1 ready", NoticeClass::Unblock),
            input(id, plain, Some(MessageSource::Notice)),
            started(id, plain),
            completed(id, plain),
            // A person's message with a watch's notice riding along is a person's round.
            carried(id, aside, "watch:w1", "news", NoticeClass::Decide),
            input(id, aside, Some(MessageSource::Human)),
            started(id, aside),
            completed(id, aside),
        ],
    );
    let source = |kind: &EventKind| match kind {
        EventKind::AgentRound { sources, .. } => sources.clone(),
        _ => panic!("a round"),
    };
    assert_eq!(source(&ended[0]), vec![RoundSource::Reminder]);
    assert_eq!(source(&ended[1]), vec![RoundSource::Notice]);
    assert_eq!(source(&ended[2]), vec![RoundSource::Human]);
}

#[test]
fn a_failed_decision_does_not_count() {
    let id = AgentId::new();
    let instance = SessionInstanceId::new();
    let key = mcp_key(id, instance);
    let message = MessageId::new();
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            mcp_session(id, instance),
            input(id, message, Some(MessageSource::Notice)),
            started(id, message),
            mcp(&key, "agent_send", ToolLifecycle::Running),
            mcp(
                &key,
                "agent_send",
                ToolLifecycle::Terminal {
                    outcome: ToolOutcome::Refused {
                        evidence: RefusalEvidence::McpBusinessRefused,
                    },
                },
            ),
            completed(id, message),
        ],
    );
    let EventKind::AgentRound { decided, tools, .. } = &ended[0] else {
        panic!("a round")
    };
    assert!(!decided, "a send that failed decided nothing");
    assert_eq!(tools, &vec!["agent_send".to_owned()]);
}

fn steer(id: AgentId, message: MessageId, from: Option<MessageSource>) -> EventKind {
    EventKind::AgentSteered {
        id,
        message_id: message,
        parent_message_id: None,
        text: "also".into(),
        from,
        attachments: vec![],
    }
}

#[test]
fn independent_tools_before_the_turn_do_not_join_steered_messages() {
    let id = AgentId::new();
    let (first, steered) = (MessageId::new(), MessageId::new());
    let teammate = AgentId::new();
    let instance = SessionInstanceId::new();
    let key = mcp_key(id, instance);
    let mut rounds = Rounds::default();
    // A steered message comes with its own event only: no input is written for it.
    let ended = run(
        &mut rounds,
        vec![
            mcp_session(id, instance),
            mcp(&key, "task_update", ToolLifecycle::Running),
            started(id, first),
            mcp(&key, "task_update", succeeded()),
            steer(
                id,
                steered,
                Some(MessageSource::Agent { agent_id: teammate }),
            ),
            EventKind::AgentSteerRead {
                id,
                message_id: steered,
            },
            completed(id, first),
            // The next turn starts with nothing carried over.
            started(id, MessageId::new()),
        ],
    );
    assert_eq!(ended.len(), 1);
    let EventKind::AgentRound {
        message_ids,
        sources,
        decided,
        tools,
        ..
    } = &ended[0]
    else {
        panic!("a round")
    };
    assert_eq!(message_ids, &vec![first, steered]);
    assert_eq!(
        sources,
        &vec![RoundSource::Teammate { agent_id: teammate }],
        "the steered message's source is recorded"
    );
    assert!(
        !decided,
        "the independent execution did not start during this turn"
    );
    assert!(tools.is_empty());
}

#[test]
fn a_steer_from_before_the_field_existed_is_a_persons() {
    let id = AgentId::new();
    let (first, steered) = (MessageId::new(), MessageId::new());
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            started(id, first),
            steer(id, steered, None),
            EventKind::AgentSteerRead {
                id,
                message_id: steered,
            },
            completed(id, first),
        ],
    );
    let EventKind::AgentRound { sources, .. } = &ended[0] else {
        panic!("a round")
    };
    assert_eq!(sources, &vec![RoundSource::Human]);
}

#[test]
fn a_notice_carried_during_its_turn_is_in_the_round() {
    // The hub may write `notice.carried` after the turn has started (a person's message is
    // queued before its notices are marked): the round still takes them.
    let id = AgentId::new();
    let message = MessageId::new();
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            input(id, message, Some(MessageSource::Human)),
            started(id, message),
            carried(id, message, "watch:w1", "news", NoticeClass::Decide),
            completed(id, message),
        ],
    );
    let EventKind::AgentRound { notices, .. } = &ended[0] else {
        panic!("a round")
    };
    assert_eq!(
        notices,
        &vec![RoundNotice {
            line: "news".into(),
            class: NoticeClass::Decide,
        }]
    );
}

#[test]
fn a_notice_carried_after_its_turn_ended_stays_out_of_the_table() {
    let id = AgentId::new();
    let message = MessageId::new();
    let mut rounds = Rounds::default();
    let ended = run(
        &mut rounds,
        vec![
            input(id, message, Some(MessageSource::Human)),
            started(id, message),
            completed(id, message),
            // Too late for its round: dropped, not kept for a message that will not start.
            carried(id, message, "progress", "late", NoticeClass::Batch),
        ],
    );
    assert_eq!(ended.len(), 1);
    assert!(rounds.carried.is_empty(), "the late notice was not kept");
    assert!(rounds.ended_set.contains(&message));
    // Nothing of it reaches a later round either.
    let later = MessageId::new();
    let next = run(&mut rounds, vec![started(id, later), completed(id, later)]);
    let EventKind::AgentRound { notices, .. } = &next[0] else {
        panic!("a round")
    };
    assert!(notices.is_empty());
}

#[test]
fn a_removed_agent_leaves_nothing_behind() {
    let id = AgentId::new();
    let message = MessageId::new();
    let mut rounds = Rounds::default();
    // Its waiting message and its carried notices are dropped with it.
    run(
        &mut rounds,
        vec![
            carried(id, message, "watch:w1", "news", NoticeClass::Decide),
            input(id, message, Some(MessageSource::Notice)),
            EventKind::AgentToolUsed {
                id,
                tool: "agent_send".into(),
                ok: true,
            },
            EventKind::AgentRemoved {
                id,
                name: "kai".into(),
            },
        ],
    );
    assert!(rounds.lanes.is_empty());
    assert!(rounds.waiting.is_empty());
    assert!(rounds.carried.is_empty());
    // A turn that starts afterwards knows nothing of the removed agent's message.
    let ended = run(
        &mut rounds,
        vec![started(id, message), completed(id, message)],
    );
    let EventKind::AgentRound {
        sources, notices, ..
    } = &ended[0]
    else {
        panic!("a round")
    };
    assert!(sources.is_empty() && notices.is_empty());
}

#[test]
fn the_round_serializes_its_unknown_tokens_as_null() {
    let kind = EventKind::AgentRound {
        id: AgentId::new(),
        message_ids: vec![],
        sources: vec![RoundSource::Human],
        notices: vec![],
        tokens: None,
        tools: vec![],
        decided: false,
        prompt_via_file: false,
    };
    let value = serde_json::to_value(&kind).unwrap();
    assert_eq!(value["type"], "agent.round");
    assert!(value["data"]["tokens"].is_null());
    assert_eq!(value["data"]["sources"][0]["kind"], "human");
}

#[test]
fn a_steer_read_binds_to_its_receipt_even_when_the_ack_is_late() {
    let id = AgentId::new();
    let (first, next, early, late) = (
        MessageId::new(),
        MessageId::new(),
        MessageId::new(),
        MessageId::new(),
    );
    let mut rounds = Rounds::default();
    let accepted = |message_id, parent_message_id| EventKind::AgentSteered {
        id,
        message_id,
        parent_message_id: Some(parent_message_id),
        text: "also".into(),
        from: Some(MessageSource::Notice),
        attachments: vec![],
    };
    let ended = run(
        &mut rounds,
        vec![
            started(id, first),
            EventKind::AgentSteerRead {
                id,
                message_id: early,
            },
            accepted(early, first),
            completed(id, first),
            started(id, next),
            accepted(late, first),
            EventKind::AgentSteerRead {
                id,
                message_id: late,
            },
            completed(id, next),
        ],
    );
    assert!(
        matches!(&ended[0], EventKind::AgentRound { message_ids, sources, .. }
        if message_ids == &[first, early] && sources == &[RoundSource::Notice])
    );
    assert!(
        matches!(&ended[1], EventKind::AgentRound { message_ids, .. }
        if message_ids == &[next])
    );
}

#[test]
fn late_execution_terminal_cannot_decide_the_next_round() {
    let id = AgentId::new();
    let instance = SessionInstanceId::new();
    let key = mcp_key(id, instance);
    let first = MessageId::new();
    let second = MessageId::new();
    let ended = run(
        &mut Rounds::default(),
        vec![
            mcp_session(id, instance),
            started(id, first),
            mcp(&key, "task_complete", ToolLifecycle::Running),
            completed(id, first),
            started(id, second),
            mcp(&key, "task_complete", succeeded()),
            completed(id, second),
        ],
    );
    assert!(
        matches!(&ended[0], EventKind::AgentRound { tools, decided: false, .. } if tools == &["task_complete"])
    );
    assert!(
        matches!(&ended[1], EventKind::AgentRound { tools, decided: false, .. } if tools.is_empty())
    );
}
