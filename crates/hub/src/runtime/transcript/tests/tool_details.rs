use super::{
    AgentId, EventKind, Fold, MessageId, StopReason, ToolDetail, ToolStatus, TranscriptItem, ev,
};

#[test]
fn slices_timeline_entries_and_slims_tool_details() {
    let id = AgentId::new();
    let msgs: Vec<MessageId> = (0..5).map(|_| MessageId::new()).collect();
    let build_fold = || {
        let mut fold = Fold::default();
        let mut seq = 1;
        for (i, &m) in msgs.iter().enumerate() {
            fold.push(&ev(
                seq,
                EventKind::AgentInput {
                    id,
                    message_id: m,
                    text: format!("turn {i}"),
                    from: None,
                    reply_to: None,
                    thread: None,
                    reply_excerpt: None,
                    attachments: Vec::new(),
                    notices: Vec::new(),
                    queued: false,
                    queued_reason: None,
                },
            ));
            seq += 1;
            fold.push(&ev(seq, EventKind::AgentTurnStarted { id, message_id: m }));
            seq += 1;
            fold.push(&ev(
                seq,
                EventKind::AgentToolCall {
                    id,
                    tool_call_id: format!("tc-{i}"),
                    title: format!("run step {i}"),
                    kind: Some("bash".into()),
                    status: ToolStatus::Completed,
                },
            ));
            seq += 1;
            fold.push(&ev(
                seq,
                EventKind::AgentToolOutput {
                    id,
                    tool_call_id: format!("tc-{i}"),
                    text: format!("huge output {i}"),
                },
            ));
            seq += 1;
            fold.push(&ev(
                seq,
                EventKind::AgentTurnCompleted {
                    id,
                    message_id: m,
                    stop_reason: StopReason::EndTurn,
                },
            ));
            seq += 1;
        }
        fold
    };

    let fold = build_fold();
    let (latest, total, has_more) = fold.page(Some(4), None, true);
    assert_eq!(total, 10);
    assert!(has_more);
    assert_eq!(latest.len(), 4);
    let latest_0 = latest[1].as_turn().expect("turn 3");
    let latest_1 = latest[3].as_turn().expect("turn 4");
    assert_eq!(latest_0.message_id, msgs[3]);
    assert_eq!(latest_1.message_id, msgs[4]);
    match &latest_0.items[0] {
        TranscriptItem::ToolCall {
            output,
            detail,
            has_detail,
            ..
        } => {
            assert!(output.is_none());
            assert!(detail.is_none());
            assert_eq!(*has_detail, Some(true));
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
    // The fold itself is untouched: a cached fold serves every page.
    assert_eq!(fold.entries.len(), 10);
    assert!(matches!(
        &fold.entries[7].as_turn().unwrap().items[0],
        TranscriptItem::ToolCall {
            output: Some(_),
            ..
        }
    ));

    let (older, total2, has_more2) = fold.page(Some(4), Some(latest[0].seq()), true);
    assert_eq!(total2, 10);
    assert!(has_more2);
    assert_eq!(older[1].as_turn().unwrap().message_id, msgs[1]);
    assert_eq!(older[3].as_turn().unwrap().message_id, msgs[2]);

    let (oldest, _, has_more3) = fold.page(Some(5), Some(older[0].seq()), false);
    assert!(!has_more3);
    assert_eq!(oldest.len(), 2);
    assert_eq!(oldest[1].as_turn().unwrap().message_id, msgs[0]);

    // Everything before a cursor (no limit), and a cursor at seq 0 is an empty page.
    let (before, _, more) = fold.page(None, Some(latest[0].seq()), false);
    assert_eq!(before.len(), 6);
    assert!(!more);
    let (none, _, _) = fold.page(Some(2), Some(0), false);
    assert!(none.is_empty());

    let (out, det) = fold.tool_call(msgs[3], "tc-3").expect("tool call found");
    assert_eq!(out.as_deref(), Some("huge output 3"));
    assert!(det.is_none());
    assert!(
        fold.tool_call(msgs[3], "tc-3").is_some(),
        "reading a call leaves it in the fold"
    );
    assert!(fold.approx_bytes() > 0);
}

#[test]
fn command_details_survive_updates_and_active_snapshot() {
    let id = AgentId::new();
    let message_id = MessageId::new();
    let call = "command-1";
    let mut fold = Fold::default();
    let kinds = [
        EventKind::AgentInput {
            id,
            message_id,
            text: "run".into(),
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: vec![],
            notices: vec![],
            queued: false,
            queued_reason: None,
        },
        EventKind::AgentTurnStarted { id, message_id },
        EventKind::AgentToolCall {
            id,
            tool_call_id: call.into(),
            title: "Run".into(),
            kind: Some("execute".into()),
            status: ToolStatus::InProgress,
        },
        EventKind::AgentToolDetail {
            id,
            tool_call_id: call.into(),
            detail: ToolDetail {
                command: Some("printf command-log".into()),
                cwd: Some("/repo".into()),
                ..Default::default()
            },
        },
        EventKind::AgentToolOutput {
            id,
            tool_call_id: call.into(),
            text: "command-log".into(),
        },
        EventKind::AgentToolDetail {
            id,
            tool_call_id: call.into(),
            detail: ToolDetail {
                exit_code: Some(7),
                duration_ms: Some(25),
                ..Default::default()
            },
        },
        EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: call.into(),
            title: Some("Finished".into()),
            status: Some(ToolStatus::Failed),
        },
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        fold.push(&ev(i as u64 + 1, kind));
    }
    let (entries, _, _) = fold.page(Some(1), None, true);
    let TranscriptItem::ToolCall {
        title,
        status,
        output,
        detail,
        has_detail,
        ..
    } = &entries[0].as_turn().unwrap().items[0]
    else {
        panic!("expected command");
    };
    assert_eq!(title, "printf command-log");
    assert_eq!(*status, ToolStatus::Failed);
    assert_eq!(output.as_deref(), Some("command-log"));
    assert_eq!(*has_detail, None);
    let detail = detail.as_ref().unwrap();
    assert_eq!(detail.command.as_deref(), Some("printf command-log"));
    assert_eq!(detail.cwd.as_deref(), Some("/repo"));
    assert_eq!(detail.exit_code, Some(7));
    assert_eq!(detail.duration_ms, Some(25));

    fold.push(&ev(
        8,
        EventKind::AgentToolCall {
            id,
            tool_call_id: "exit-only".into(),
            title: "true".into(),
            kind: Some("execute".into()),
            status: ToolStatus::Completed,
        },
    ));
    fold.push(&ev(
        9,
        EventKind::AgentToolDetail {
            id,
            tool_call_id: "exit-only".into(),
            detail: ToolDetail {
                exit_code: Some(0),
                ..Default::default()
            },
        },
    ));
    fold.push(&ev(
        10,
        EventKind::AgentTurnCompleted {
            id,
            message_id,
            stop_reason: StopReason::EndTurn,
        },
    ));
    let (completed, _, _) = fold.page(Some(1), None, true);
    let TranscriptItem::ToolCall {
        has_detail, detail, ..
    } = &completed[0].as_turn().unwrap().items[1]
    else {
        panic!("expected exit-only command");
    };
    assert_eq!(*has_detail, Some(true));
    assert!(detail.is_none());
    let (_, detail) = fold.tool_call(message_id, "exit-only").unwrap();
    assert_eq!(detail.unwrap().exit_code, Some(0));
}

#[test]
fn repeated_tool_starts_fold_into_one_call_per_turn() {
    // The audited Orion and Yara sequences each contain two starts and one
    // completion. Reproduce their event ordering with representative payloads.
    for (first, repeated, completed) in [(14519, 14551, 14659), (14641, 14865, 15094)] {
        let id = AgentId::new();
        let other = AgentId::new();
        let message_id = MessageId::new();
        let call = "reused-call";
        let mut fold = Fold::for_agent(id);
        let input = |message_id| EventKind::AgentInput {
            id,
            message_id,
            text: "run".into(),
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: vec![],
            notices: vec![],
            queued: false,
            queued_reason: None,
        };
        let start = |agent, title: &str, kind: Option<&str>| EventKind::AgentToolCall {
            id: agent,
            tool_call_id: call.into(),
            title: title.into(),
            kind: kind.map(str::to_owned),
            status: ToolStatus::InProgress,
        };
        let detail = |detail| EventKind::AgentToolDetail {
            id,
            tool_call_id: call.into(),
            detail,
        };
        let output = |id, text: &str| EventKind::AgentToolOutput {
            id,
            tool_call_id: call.into(),
            text: text.into(),
        };
        let update = |status| EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: call.into(),
            title: Some("Finished".into()),
            status: Some(status),
        };
        for (seq, event) in [
            (first - 2, input(message_id)),
            (first - 1, EventKind::AgentTurnStarted { id, message_id }),
            (first, start(id, "Run", Some("execute"))),
            (first + 1, detail(ToolDetail {
                command: Some("printf log".into()),
                cwd: Some("/repo".into()),
                ..Default::default()
            })),
            (first + 2, output(id, "prefix\n")),
            (first + 3, EventKind::AgentOutput {
                id,
                stream: crossagents_core::OutputStream::Text,
                text: "interleaved".into(),
            }),
            (repeated, start(id, "Run again", None)),
            (repeated + 1, output(id, "suffix\n")),
            (repeated + 2, detail(ToolDetail {
                exit_code: Some(7),
                ..Default::default()
            })),
            (completed, update(ToolStatus::Failed)),
            (completed + 1, start(id, "Late start", None)),
            (completed + 2, update(ToolStatus::InProgress)),
            (completed + 3, start(other, "Unrelated", Some("read"))),
            (completed + 4, output(other, "unrelated")),
        ] {
            fold.push(&ev(seq, event));
        }

        let (active, _, _) = fold.page(None, None, true);
        let items = &active[1].as_turn().unwrap().items;
        assert_eq!(items.len(), 2);
        let TranscriptItem::ToolCall {
            title,
            kind,
            status,
            output: active_output,
            detail: active_detail,
            has_detail,
            ..
        } = &items[0] else {
            panic!("the original tool position must be preserved");
        };
        assert_eq!(title, "printf log");
        assert_eq!(kind.as_deref(), Some("execute"));
        assert_eq!(*status, ToolStatus::Failed);
        assert_eq!(active_output.as_deref(), Some("prefix\nsuffix\n"));
        let payload = active_detail.as_ref().unwrap();
        assert_eq!(payload.cwd.as_deref(), Some("/repo"));
        assert_eq!(payload.exit_code, Some(7));
        assert_eq!(*has_detail, None);

        fold.push(&ev(completed + 5, EventKind::AgentTurnCompleted {
            id, message_id, stop_reason: StopReason::EndTurn,
        }));
        fold.push(&ev(completed + 6, output(id, "late\n")));
        let (slim, _, _) = fold.page(None, None, true);
        let items = &slim[1].as_turn().unwrap().items;
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], TranscriptItem::ToolCall {
            status: ToolStatus::Failed, output: None, detail: None, has_detail: Some(true), ..
        }));
        let (log, lazy_detail) = fold.tool_call(message_id, call).unwrap();
        assert_eq!(log.as_deref(), Some("prefix\nsuffix\nlate\n"));
        assert_eq!(lazy_detail.as_ref(), Some(payload));

        let next = MessageId::new();
        fold.push(&ev(completed + 7, input(next)));
        fold.push(&ev(completed + 8, start(id, "Late start after turn", None)));
        assert!(fold.turns().all(|turn| turn.message_id != next));
        fold.push(&ev(completed + 9, EventKind::AgentTurnStarted { id, message_id: next }));
        fold.push(&ev(completed + 10, start(id, "New turn", Some("read"))));
        fold.push(&ev(completed + 11, output(id, "new turn")));
        let turns: Vec<_> = fold.turns().collect();
        assert_eq!(turns.len(), 2);
        assert!(matches!(&turns[0].items[0], TranscriptItem::ToolCall {
            status: ToolStatus::Failed, output: Some(log), ..
        } if log == "prefix\nsuffix\nlate\n"));
        assert!(matches!(&turns[1].items[..], [TranscriptItem::ToolCall {
            status: ToolStatus::InProgress, output: Some(log), detail: None, ..
        }] if log == "new turn"));
        assert_eq!(fold.tool_call(message_id, call).unwrap(), (log, lazy_detail));
        assert_eq!(fold.tool_call(next, call).unwrap(), (Some("new turn".into()), None));
        assert!(fold.tool_call(MessageId::new(), call).is_none());

        fold.push(&ev(completed + 12, update(ToolStatus::Completed)));
        fold.push(&ev(completed + 13, start(id, "Late start", None)));
        fold.push(&ev(completed + 14, EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: call.into(),
            title: Some("Late update".into()),
            status: Some(ToolStatus::Pending),
        }));
        assert!(matches!(&fold.turns().last().unwrap().items[..], [TranscriptItem::ToolCall {
            title, status: ToolStatus::Completed, output: Some(log), ..
        }] if title == "Finished" && log == "new turn"));
    }
}
