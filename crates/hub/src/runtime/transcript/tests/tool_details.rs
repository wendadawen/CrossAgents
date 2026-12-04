use super::{
    AgentId, EventKind, FAILURE, Fold, MessageId, SUCCESS, SessionInstanceId, StopReason,
    ToolDetail, ToolLifecycle, ToolOutcome, TranscriptItem, UnknownEvidence, delta, ev, snapshot,
    start, tool_key, update,
};
use crossagents_api_types::ToolDetailTarget;

#[test]
fn slices_timeline_entries_and_slims_tool_details() {
    let id = AgentId::new();
    let msgs: Vec<MessageId> = (0..5).map(|_| MessageId::new()).collect();
    let session = SessionInstanceId::new();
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
                start(
                    tool_key(id, session, m, &format!("tc-{i}")),
                    format!("run step {i}"),
                    Some("bash".into()),
                    SUCCESS,
                ),
            ));
            seq += 1;
            fold.push(&ev(
                seq,
                delta(
                    tool_key(id, session, m, &format!("tc-{i}")),
                    format!("huge output {i}"),
                ),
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

    let target = ToolDetailTarget::Key { key: tool_key(id, session, msgs[3], "tc-3") };
    let detail = fold.tool_call(&target).expect("tool call found");
    assert_eq!(detail.output.as_deref(), Some("huge output 3"));
    assert!(detail.detail.is_none());
    assert_eq!(detail.lifecycle, SUCCESS);
    assert!(
        fold.tool_call(&target).is_some(),
        "reading a call leaves it in the fold"
    );
    assert!(fold.approx_bytes() > 0);
}

#[test]
fn command_details_survive_updates_and_active_snapshot() {
    let id = AgentId::new();
    let message_id = MessageId::new();
    let call = "command-1";
    let session = SessionInstanceId::new();
    let key = tool_key(id, session, message_id, call);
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
        start(
            key.clone(),
            "Run".into(),
            Some("execute".into()),
            ToolLifecycle::Running,
        ),
        snapshot(
            key.clone(),
            ToolDetail {
                command: Some("printf command-log".into()),
                cwd: Some("/repo".into()),
                ..Default::default()
            },
        ),
        delta(key.clone(), "command-log".into()),
        snapshot(
            key.clone(),
            ToolDetail {
                exit_code: Some(7),
                duration_ms: Some(25),
                ..Default::default()
            },
        ),
        update(key.clone(), Some("Finished".into()), FAILURE),
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        fold.push(&ev(i as u64 + 1, kind));
    }
    let (entries, _, _) = fold.page(Some(1), None, true);
    let TranscriptItem::ToolCall {
        title,
        lifecycle,
        output,
        detail,
        has_detail,
        ..
    } = &entries[0].as_turn().unwrap().items[0]
    else {
        panic!("expected command");
    };
    assert_eq!(title, "printf command-log");
    assert_eq!(*lifecycle, FAILURE);
    assert_eq!(output.as_deref(), Some("command-log"));
    assert_eq!(*has_detail, None);
    let detail = detail.as_ref().unwrap();
    assert_eq!(detail.command.as_deref(), Some("printf command-log"));
    assert_eq!(detail.cwd.as_deref(), Some("/repo"));
    assert_eq!(detail.exit_code, Some(7));
    assert_eq!(detail.duration_ms, Some(25));

    fold.push(&ev(
        8,
        start(
            tool_key(id, session, message_id, "exit-only"),
            "true".into(),
            Some("execute".into()),
            SUCCESS,
        ),
    ));
    fold.push(&ev(
        9,
        snapshot(
            tool_key(id, session, message_id, "exit-only"),
            ToolDetail {
                exit_code: Some(0),
                ..Default::default()
            },
        ),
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
    let detail = fold.tool_call(&ToolDetailTarget::Key {
        key: tool_key(id, session, message_id, "exit-only"),
    }).unwrap();
    assert_eq!(detail.detail.unwrap().exit_code, Some(0));
    assert_eq!(detail.lifecycle, SUCCESS);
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
        let session = SessionInstanceId::new();
        let key = tool_key(id, session, message_id, call);
        let start = |agent, title: &str, kind: Option<&str>| {
            super::start(
                tool_key(agent, session, message_id, call),
                title.into(),
                kind.map(str::to_owned),
                ToolLifecycle::Running,
            )
        };
        let detail = |detail| snapshot(key.clone(), detail);
        let output =
            |agent, text: &str| delta(tool_key(agent, session, message_id, call), text.into());
        let update = |lifecycle| super::update(key.clone(), Some("Finished".into()), lifecycle);
        for (seq, event) in [
            (first - 2, input(message_id)),
            (first - 1, EventKind::AgentTurnStarted { id, message_id }),
            (first, start(id, "Run", Some("execute"))),
            (
                first + 1,
                detail(ToolDetail {
                    command: Some("printf log".into()),
                    cwd: Some("/repo".into()),
                    ..Default::default()
                }),
            ),
            (first + 2, output(id, "prefix\n")),
            (
                first + 3,
                EventKind::AgentOutput {
                    id,
                    stream: crossagents_core::OutputStream::Text,
                    text: "interleaved".into(),
                },
            ),
            (repeated, start(id, "Run again", None)),
            (repeated + 1, output(id, "suffix\n")),
            (
                repeated + 2,
                detail(ToolDetail {
                    exit_code: Some(7),
                    ..Default::default()
                }),
            ),
            (completed, update(FAILURE)),
            (completed + 1, start(id, "Late start", None)),
            (completed + 2, update(ToolLifecycle::Running)),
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
            lifecycle,
            output: active_output,
            detail: active_detail,
            has_detail,
            ..
        } = &items[0]
        else {
            panic!("the original tool position must be preserved");
        };
        assert_eq!(title, "printf log");
        assert_eq!(kind.as_deref(), Some("execute"));
        assert_eq!(*lifecycle, FAILURE);
        assert_eq!(active_output.as_deref(), Some("prefix\nsuffix\n"));
        let payload = active_detail.as_ref().unwrap();
        assert_eq!(payload.cwd.as_deref(), Some("/repo"));
        assert_eq!(payload.exit_code, Some(7));
        assert_eq!(*has_detail, None);

        fold.push(&ev(
            completed + 5,
            EventKind::AgentTurnCompleted {
                id,
                message_id,
                stop_reason: StopReason::EndTurn,
            },
        ));
        fold.push(&ev(completed + 6, output(id, "late\n")));
        let (slim, _, _) = fold.page(None, None, true);
        let items = &slim[1].as_turn().unwrap().items;
        assert_eq!(items.len(), 2);
        assert!(matches!(
            &items[0],
            TranscriptItem::ToolCall {
                lifecycle: FAILURE,
                output: None,
                detail: None,
                has_detail: Some(true),
                ..
            }
        ));
        let target = ToolDetailTarget::Key { key: key.clone() };
        let lazy = fold.tool_call(&target).unwrap();
        assert_eq!(lazy.output.as_deref(), Some("prefix\nsuffix\nlate\n"));
        assert_eq!(lazy.detail.as_ref(), Some(payload));
        assert_eq!(lazy.lifecycle, FAILURE);

        let next = MessageId::new();
        fold.push(&ev(completed + 7, input(next)));
        fold.push(&ev(completed + 8, start(id, "Late start after turn", None)));
        assert!(fold.turns().all(|turn| turn.message_id != next));
        fold.push(&ev(
            completed + 9,
            EventKind::AgentTurnStarted {
                id,
                message_id: next,
            },
        ));
        let next_key = tool_key(id, session, next, call);
        fold.push(&ev(
            completed + 10,
            super::start(
                next_key.clone(),
                "New turn".into(),
                Some("read".into()),
                ToolLifecycle::Running,
            ),
        ));
        fold.push(&ev(
            completed + 11,
            delta(next_key.clone(), "new turn".into()),
        ));
        let turns: Vec<_> = fold.turns().collect();
        assert_eq!(turns.len(), 2);
        assert!(matches!(&turns[0].items[0], TranscriptItem::ToolCall {
            lifecycle: FAILURE, output: Some(log), ..
        } if log == "prefix\nsuffix\nlate\n"));
        assert!(matches!(&turns[1].items[..], [TranscriptItem::ToolCall {
            lifecycle: ToolLifecycle::Running, output: Some(log), detail: None, ..
        }] if log == "new turn"));
        assert_eq!(fold.tool_call(&target).unwrap(), lazy);
        assert_eq!(
            fold.tool_call(&ToolDetailTarget::Key { key: next_key.clone() }).unwrap().output.as_deref(),
            Some("new turn")
        );
        assert!(fold.tool_call(&ToolDetailTarget::Key {
            key: tool_key(id, session, MessageId::new(), call),
        }).is_none());

        fold.push(&ev(completed + 12, update(SUCCESS))); // conflicting old terminal
        fold.push(&ev(
            completed + 13,
            super::update(next_key.clone(), Some("Finished".into()), SUCCESS),
        ));
        fold.push(&ev(
            completed + 14,
            super::update(
                next_key.clone(),
                Some("Late update".into()),
                ToolLifecycle::Pending,
            ),
        ));
        assert!(
            matches!(&fold.turns().last().unwrap().items[..], [TranscriptItem::ToolCall {
            title, lifecycle: SUCCESS, output: Some(log), ..
        }] if title == "Finished" && log == "new turn")
        );
    }
}

#[test]
fn historical_unkeyed_status_remains_unknown_and_late_reuse_is_unmatched() {
    use crossagents_core::ToolStatus;
    let agent = AgentId::new();
    let first = MessageId::new();
    let second = MessageId::new();
    let mut fold = Fold::for_agent(agent);
    let start = || EventKind::AgentToolCall {
        id: agent,
        tool_call_id: "same".into(),
        title: "command".into(),
        kind: Some("execute".into()),
        status: ToolStatus::Completed,
    };
    let output = |text: &str| EventKind::AgentToolOutput {
        id: agent,
        tool_call_id: "same".into(),
        text: text.into(),
    };
    for (seq, event) in [
        (
            1,
            EventKind::AgentTurnStarted {
                id: agent,
                message_id: first,
            },
        ),
        (2, start()),
        (3, output("first")),
        (
            4,
            EventKind::AgentTurnCompleted {
                id: agent,
                message_id: first,
                stop_reason: StopReason::EndTurn,
            },
        ),
        (
            5,
            EventKind::AgentTurnStarted {
                id: agent,
                message_id: second,
            },
        ),
        (6, start()),
        (7, output("ambiguous")),
    ] {
        fold.push(&ev(seq, event));
    }
    let target = |message_id| ToolDetailTarget::Legacy {
        agent_id: agent,
        message_id,
        tool_call_id: "same".into(),
    };
    let old = fold.tool_call(&target(first)).unwrap();
    let next = fold.tool_call(&target(second)).unwrap();
    let unknown = ToolLifecycle::Terminal {
        outcome: ToolOutcome::Unknown {
            evidence: UnknownEvidence::LegacyMissingEvidence,
        },
    };
    assert_eq!(old.key, None);
    assert_eq!(next.key, None);
    assert_eq!(old.lifecycle, unknown);
    assert_eq!(next.lifecycle, unknown);
    assert_eq!(old.output.as_deref(), Some("first"));
    assert_eq!(next.output, None);
}

#[test]
fn first_started_observation_applies_output_and_detail_payload() {
    let id = AgentId::new();
    let message_id = MessageId::new();
    let session = SessionInstanceId::new();
    let key = tool_key(id, session, message_id, "combined");
    let delta_key = tool_key(id, session, message_id, "delta-only");
    let target = ToolDetailTarget::Key { key: key.clone() };
    let mut fold = Fold::default();
    let mut started = start(
        key.clone(),
        "Run".into(),
        Some("execute".into()),
        ToolLifecycle::Running,
    );
    let EventKind::AgentToolObserved {
        output_delta,
        detail_snapshot,
        ..
    } = &mut started
    else {
        panic!("expected observation");
    };
    *output_delta = Some("delta".into());
    *detail_snapshot = Some(ToolDetail {
        command: Some("printf log".into()),
        output: Some("snapshot".into()),
        ..Default::default()
    });
    let mut delta_only = start(
        delta_key.clone(),
        "Delta call".into(),
        Some("execute".into()),
        ToolLifecycle::Running,
    );
    let EventKind::AgentToolObserved {
        output_delta,
        detail_snapshot,
        ..
    } = &mut delta_only
    else {
        panic!("expected observation");
    };
    *output_delta = Some("first delta".into());
    *detail_snapshot = Some(ToolDetail {
        command: Some("printf delta".into()),
        ..Default::default()
    });
    fold.push(&ev(1, EventKind::AgentTurnStarted { id, message_id }));
    fold.push(&ev(2, started));

    let first = fold.tool_call(&target).expect("started call");
    assert_eq!(first.output.as_deref(), Some("snapshot"));
    assert_eq!(first.detail.unwrap().command.as_deref(), Some("printf log"));
    fold.push(&ev(3, delta(key, "+tail".into())));
    let updated = fold.tool_call(&target).expect("updated call");
    assert_eq!(updated.output.as_deref(), Some("snapshot+tail"));
    assert_eq!(updated.detail.unwrap().output.as_deref(), Some("snapshot+tail"));
    fold.push(&ev(4, delta_only));
    let delta_call = fold
        .tool_call(&ToolDetailTarget::Key { key: delta_key })
        .expect("delta call");
    assert_eq!(delta_call.output.as_deref(), Some("first delta"));
    assert_eq!(delta_call.detail.unwrap().command.as_deref(), Some("printf delta"));
    let (entries, _, _) = fold.page(None, None, false);
    assert!(matches!(
        &entries.last().unwrap().as_turn().unwrap().items[0],
        TranscriptItem::ToolCall { title, output: Some(output), .. }
            if title == "printf log" && output == "snapshot+tail"
    ));
}
