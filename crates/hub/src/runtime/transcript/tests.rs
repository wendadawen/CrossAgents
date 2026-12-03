use chrono::Utc;
use crossagents_core::{
    AgentId, EVENT_SCHEMA_VERSION, MessageSource, OutputStream, QueuedReason, StopReason,
    ToolDetail, ToolStatus,
};
use uuid::Uuid;

use super::*;

fn ev(seq: u64, kind: EventKind) -> Event {
    Event {
        seq,
        id: Uuid::now_v7(),
        ts: Utc::now(),
        schema: EVENT_SCHEMA_VERSION,
        kind,
    }
}

#[test]
fn groups_output_and_tools_by_turn() {
    let id = AgentId::new();
    let (m1, m2, m3) = (MessageId::new(), MessageId::new(), MessageId::new());
    let out = |text: &str, stream| EventKind::AgentOutput {
        id,
        stream,
        text: text.into(),
    };
    let kinds = vec![
        EventKind::AgentInput {
            id,
            message_id: m1,
            text: "hi".into(),
            queued: false,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        },
        EventKind::AgentTurnStarted { id, message_id: m1 },
        out("thinking", OutputStream::Thought),
        out("hel", OutputStream::Text),
        out("lo", OutputStream::Text),
        EventKind::AgentToolCall {
            id,
            tool_call_id: "t1".into(),
            title: "Read".into(),
            kind: Some("read".into()),
            status: ToolStatus::InProgress,
        },
        // A message queued while the first turn runs.
        EventKind::AgentInput {
            id,
            message_id: m2,
            text: "next".into(),
            queued: true,
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        },
        // One taken back before it started.
        EventKind::AgentInput {
            id,
            message_id: m3,
            text: "never mind".into(),
            queued: true,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        },
        EventKind::AgentInputWithdrawn { id, message_id: m3 },
        EventKind::AgentToolCallUpdated {
            id,
            tool_call_id: "t1".into(),
            title: Some("Read a.rs".into()),
            status: Some(ToolStatus::Completed),
        },
        EventKind::AgentToolOutput {
            id,
            tool_call_id: "t1".into(),
            text: "fn main".into(),
        },
        EventKind::AgentToolDetail {
            id,
            tool_call_id: "t1".into(),
            detail: ToolDetail {
                exit_code: Some(0),
                ..ToolDetail::default()
            },
        },
        EventKind::AgentWarning {
            id,
            message: "retrying".into(),
        },
        EventKind::AgentTurnDiff {
            id,
            diff: "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n"
                .into(),
            message_id: None,
            source: None,
        },
        out("done", OutputStream::Text),
        EventKind::AgentUsage {
            id,
            used: 10,
            size: 100,
            cost_usd: None,
            tokens: None,
        },
        EventKind::AgentTurnCompleted {
            id,
            message_id: m1,
            stop_reason: StopReason::EndTurn,
        },
    ];
    let mut fold = Fold::default();
    for (i, kind) in kinds.into_iter().enumerate() {
        fold.push(&ev(i as u64 + 1, kind));
    }

    assert_eq!(fold.last_seq, 17);
    let turns: Vec<&TranscriptTurn> = fold.turns().collect();
    assert_eq!(turns.len(), 3);
    let first = turns[0];
    assert_eq!(first.stop_reason, Some(StopReason::EndTurn));
    assert_eq!(first.from, Some(MessageSource::Human));
    assert_eq!(
        first.items,
        vec![
            TranscriptItem::Output {
                stream: OutputStream::Thought,
                text: "thinking".into()
            },
            TranscriptItem::Output {
                stream: OutputStream::Text,
                text: "hello".into()
            },
            TranscriptItem::ToolCall {
                tool_call_id: "t1".into(),
                title: "Read a.rs".into(),
                kind: Some("read".into()),
                status: ToolStatus::Completed,
                output: Some("fn main".into()),
                detail: Some(Box::new(ToolDetail {
                    exit_code: Some(0),
                    ..ToolDetail::default()
                })),
                has_detail: None,
            },
            TranscriptItem::Warning {
                message: "retrying".into()
            },
            TranscriptItem::Output {
                stream: OutputStream::Text,
                text: "done".into()
            },
        ]
    );
    let stat = first.diff.as_ref().expect("turn diff");
    assert_eq!(stat.files.len(), 1);
    assert_eq!(stat.files[0].path, "a.rs");
    assert_eq!((stat.added, stat.removed), (1, 1));
    assert_eq!(stat.source, crossagents_core::DiffSource::Driver);
    assert!(fold.diffs[&m1].contains("+y"));
    let second = turns[1];
    assert_eq!(second.input, "next");
    assert!(second.started_at.is_none() && second.items.is_empty());
    // Taken back before it started: the row stays, marked, as the live events show it.
    let third = turns[2];
    assert_eq!(third.input, "never mind");
    assert_eq!(third.withdrawn, Some(true));
    assert!(third.started_at.is_none());
    assert_eq!(fold.usage.as_ref().map(|u| u.used), Some(10));
}

/// The snapshot carries what the live events said: why a waiting message waits, and
/// that one taken back stays as a marked row instead of vanishing on a reload
#[test]
fn a_reload_keeps_the_queued_reason_and_the_withdrawal() {
    let id = AgentId::new();
    let (m1, m2) = (MessageId::new(), MessageId::new());
    let input = |message_id: MessageId, text: &str, queued_reason: Option<QueuedReason>| {
        EventKind::AgentInput {
            id,
            message_id,
            text: text.into(),
            queued: queued_reason.is_some(),
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason,
        }
    };
    let mut fold = Fold::default();
    fold.push(&ev(1, input(m1, "first", None)));
    fold.push(&ev(2, EventKind::AgentTurnStarted { id, message_id: m1 }));
    fold.push(&ev(3, input(m2, "second", Some(QueuedReason::TurnRunning))));
    let turns: Vec<&TranscriptTurn> = fold.turns().collect();
    assert_eq!(
        turns[1].queued_reason,
        Some(QueuedReason::TurnRunning),
        "the reason the live event carried is missing from the snapshot"
    );

    fold.push(&ev(
        4,
        EventKind::AgentInputWithdrawn { id, message_id: m2 },
    ));
    let turns: Vec<&TranscriptTurn> = fold.turns().collect();
    assert_eq!(turns.len(), 2, "the withdrawn row must stay");
    assert_eq!(turns[1].withdrawn, Some(true));
    assert!(turns[1].started_at.is_none());

    // A turn that already started cannot be withdrawn; it stays a started turn.
    fold.push(&ev(
        5,
        EventKind::AgentInputWithdrawn { id, message_id: m1 },
    ));
    let turns: Vec<&TranscriptTurn> = fold.turns().collect();
    assert_eq!(turns[0].withdrawn, None);
    assert!(turns[0].started_at.is_some());
}

#[test]
fn a_steered_message_is_read_in_the_turn_it_joined() {
    let id = AgentId::new();
    let (m1, s1, s2, s3) = (
        MessageId::new(),
        MessageId::new(),
        MessageId::new(),
        MessageId::new(),
    );
    let kinds = vec![
        EventKind::AgentInput {
            id,
            message_id: m1,
            text: "start".into(),
            queued: false,
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued_reason: None,
        },
        EventKind::AgentTurnStarted { id, message_id: m1 },
        EventKind::AgentSteered {
            id,
            message_id: s1,
            text: "read me".into(),
            from: None,
            attachments: Vec::new(),
        },
        EventKind::AgentSteered {
            id,
            message_id: s2,
            text: "still waiting".into(),
            from: None,
            attachments: Vec::new(),
        },
        EventKind::AgentOutput {
            id,
            stream: OutputStream::Text,
            text: "working".into(),
        },
        EventKind::AgentSteerRead { id, message_id: s1 },
        // The driver reports the read and the runtime publishes the steer: the read
        // can come first and must not leave a stale unread bubble.
        EventKind::AgentSteerRead { id, message_id: s3 },
        EventKind::AgentSteered {
            id,
            message_id: s3,
            text: "read before it landed".into(),
            from: None,
            attachments: Vec::new(),
        },
    ];
    let mut fold = Fold::default();
    for (i, kind) in kinds.into_iter().enumerate() {
        fold.push(&ev(i as u64 + 1, kind));
    }
    let turns: Vec<&TranscriptTurn> = fold.turns().collect();
    assert_eq!(turns.len(), 1);
    let items = &turns[0].items;
    assert_eq!(
        items.as_slice(),
        [
            TranscriptItem::Steer {
                message_id: s1,
                text: "read me".into(),
                attachments: Vec::new(),
                read: true,
            },
            TranscriptItem::Steer {
                message_id: s2,
                text: "still waiting".into(),
                attachments: Vec::new(),
                read: false,
            },
            TranscriptItem::Output {
                stream: OutputStream::Text,
                text: "working".into(),
            },
            TranscriptItem::Steer {
                message_id: s3,
                text: "read before it landed".into(),
                attachments: Vec::new(),
                read: true,
            },
        ]
    );
}

#[test]
fn keeps_how_the_process_ended_on_the_matching_error_notice() {
    let id = AgentId::new();
    let error = |message: &str| EventKind::AgentError {
        id,
        message: message.into(),
    };
    let mut fold = Fold::default();
    fold.push(&ev(
        1,
        EventKind::AgentExited {
            id,
            cause: Some(crossagents_core::ExitCause::Crashed),
            code: Some(3),
            message: "claude crashed (exit code 3)".into(),
        },
    ));
    fold.push(&ev(2, error("claude crashed (exit code 3)")));
    fold.push(&ev(3, error("not logged in")));

    assert_eq!(fold.entries.len(), 2);
    match &fold.entries[0] {
        TimelineEntry::Notice {
            level,
            message,
            exit,
            ..
        } => {
            assert_eq!(*level, TimelineNoticeLevel::Error);
            assert_eq!(message, "claude crashed (exit code 3)");
            let exit = exit.as_ref().expect("exit attached");
            assert_eq!(exit.cause, Some(crossagents_core::ExitCause::Crashed));
            assert_eq!(exit.code, Some(3));
        }
        other => panic!("expected error notice, got {other:?}"),
    }
    match &fold.entries[1] {
        TimelineEntry::Notice {
            level,
            message,
            exit,
            ..
        } => {
            assert_eq!(*level, TimelineNoticeLevel::Error);
            assert_eq!(message, "not logged in");
            assert!(exit.is_none());
        }
        other => panic!("expected second error notice, got {other:?}"),
    }
}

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
            fold.push(&ev(
                seq,
                EventKind::AgentTurnStarted { id, message_id: m },
            ));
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
    let (latest, total, has_more) = fold.page(Some(2), None, true);
    assert_eq!(total, 5);
    assert!(has_more);
    assert_eq!(latest.len(), 2);
    let latest_0 = latest[0].as_turn().expect("turn 3");
    let latest_1 = latest[1].as_turn().expect("turn 4");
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
    assert_eq!(fold.entries.len(), 5);
    assert!(matches!(
        &fold.entries[3].as_turn().unwrap().items[0],
        TranscriptItem::ToolCall {
            output: Some(_),
            ..
        }
    ));

    let (older, total2, has_more2) = fold.page(Some(2), Some(latest_0.seq), true);
    assert_eq!(total2, 5);
    assert!(has_more2);
    assert_eq!(older[0].as_turn().unwrap().message_id, msgs[1]);
    assert_eq!(older[1].as_turn().unwrap().message_id, msgs[2]);

    let (oldest, _, has_more3) = fold.page(Some(5), Some(older[0].seq()), false);
    assert!(!has_more3);
    assert_eq!(oldest.len(), 1);
    assert_eq!(oldest[0].as_turn().unwrap().message_id, msgs[0]);

    // Everything before a cursor (no limit), and a cursor at seq 0 is an empty page.
    let (before, _, more) = fold.page(None, Some(latest_0.seq), false);
    assert_eq!(before.len(), 3);
    assert!(!more);
    let (none, _, _) = fold.page(Some(2), Some(0), false);
    assert!(none.is_empty());

    let (out, det) = fold.tool_call("tc-3").expect("tool call found");
    assert_eq!(out.as_deref(), Some("huge output 3"));
    assert!(det.is_none());
    assert!(
        fold.tool_call("tc-3").is_some(),
        "reading a call leaves it in the fold"
    );
    assert!(fold.approx_bytes() > 0);
}

#[tokio::test]
async fn the_fold_cache_keeps_a_slot_per_agent_and_lets_the_oldest_go() {
    let cache = FoldCache::default();
    let a = AgentId::new();
    {
        let mut slot = cache.lock(a).await;
        slot.scanned = 7;
    }
    assert_eq!(
        cache.lock(a).await.scanned,
        7,
        "the slot is kept between requests"
    );
    for _ in 0..FoldCache::MAX_ENTRIES + 3 {
        let id = AgentId::new();
        drop(cache.lock(id).await);
        cache.sized(id, 1);
    }
    assert_eq!(cache.len(), FoldCache::MAX_ENTRIES);
    assert_eq!(
        cache.lock(a).await.scanned,
        0,
        "the least recently used went first"
    );
    // Over the byte budget: everything but the one just sized goes.
    let big = AgentId::new();
    drop(cache.lock(big).await);
    cache.sized(big, FoldCache::MAX_BYTES + 1);
    assert_eq!(cache.len(), 1);
    cache.forget(big);
    assert_eq!(cache.len(), 0);
}

#[test]
fn a_report_without_the_window_keeps_the_one_known() {
    let usage = |used, size| TranscriptUsage {
        used,
        size,
        cost_usd: None,
        tokens: None,
        parts: None,
    };
    let merged = merge_usage(Some(usage(10_000, 200_000)), 50_000, 0, Some(0.5), None);
    assert_eq!((merged.used, merged.size), (50_000, 200_000));
    assert_eq!(merged.cost_usd, Some(0.5));
    // Neither figure: only tokens and cost move.
    let merged = merge_usage(Some(merged), 0, 0, Some(0.7), None);
    assert_eq!(
        (merged.used, merged.size, merged.cost_usd),
        (50_000, 200_000, Some(0.7))
    );
    // A window that is said wins, and nothing known before is fine.
    let merged = merge_usage(Some(merged), 60_000, 1_000_000, None, None);
    assert_eq!((merged.used, merged.size), (60_000, 1_000_000));
    let first = merge_usage(None, 5_000, 0, None, None);
    assert_eq!((first.used, first.size), (5_000, 0));
}

#[test]
fn last_output_at_advances_across_output_and_tools_and_survives_refold() {
    use chrono::TimeZone;

    let id = AgentId::new();
    let m1 = MessageId::new();
    let t = |sec: u32| Utc.with_ymd_and_hms(2026, 12, 1, 8, 0, sec).unwrap();
    let ev_at = |seq: u64, sec: u32, kind: EventKind| Event {
        seq,
        id: Uuid::now_v7(),
        ts: t(sec),
        schema: EVENT_SCHEMA_VERSION,
        kind,
    };

    let events = vec![
        ev_at(
            1,
            0,
            EventKind::AgentInput {
                id,
                message_id: m1,
                text: "run".into(),
                queued: false,
                from: Some(MessageSource::Human),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
        ),
        ev_at(2, 1, EventKind::AgentTurnStarted { id, message_id: m1 }),
        ev_at(
            3,
            5,
            EventKind::AgentOutput {
                id,
                stream: OutputStream::Text,
                text: "working".into(),
            },
        ),
        ev_at(
            4,
            10,
            EventKind::AgentToolCall {
                id,
                tool_call_id: "tc1".into(),
                title: "Bash".into(),
                kind: Some("bash".into()),
                status: ToolStatus::InProgress,
            },
        ),
        ev_at(
            5,
            15,
            EventKind::AgentToolOutput {
                id,
                tool_call_id: "tc1".into(),
                text: "ok\n".into(),
            },
        ),
        ev_at(
            6,
            20,
            EventKind::AgentToolCallUpdated {
                id,
                tool_call_id: "tc1".into(),
                title: None,
                status: Some(ToolStatus::Completed),
            },
        ),
        ev_at(
            7,
            25,
            EventKind::AgentToolDetail {
                id,
                tool_call_id: "tc1".into(),
                detail: ToolDetail {
                    exit_code: Some(0),
                    ..ToolDetail::default()
                },
            },
        ),
        ev_at(
            8,
            30,
            EventKind::AgentTurnCompleted {
                id,
                message_id: m1,
                stop_reason: StopReason::EndTurn,
            },
        ),
    ];

    // Incremental fold step-by-step
    let mut inc = Fold::default();
    inc.push(&events[0]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, None);
    inc.push(&events[1]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(1)));
    inc.push(&events[2]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(5)));
    inc.push(&events[3]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(10)));
    inc.push(&events[4]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(15)));
    inc.push(&events[5]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(20)));
    inc.push(&events[6]);
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(25)));
    inc.push(&events[7]);
    // Turn completion should not overwrite the last output timestamp.
    assert_eq!(inc.turns().next().unwrap().last_output_at, Some(t(25)));

    // Full refold from scratch produces the exact same result.
    let mut refold = Fold::default();
    for event in &events {
        refold.push(event);
    }
    assert_eq!(refold.entries, inc.entries);
    assert_eq!(refold.turns().next().unwrap().last_output_at, Some(t(25)));
}

#[test]
fn duplicate_agent_input_is_deduplicated_by_message_id() {
    let id = AgentId::new();
    let m1 = MessageId::new();
    let input_ev = |seq: u64| Event {
        seq,
        id: Uuid::now_v7(),
        ts: Utc::now(),
        schema: EVENT_SCHEMA_VERSION,
        kind: EventKind::AgentInput {
            id,
            message_id: m1,
            text: "hello".into(),
            from: None,
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued: false,
            queued_reason: None,
        },
    };
    let mut fold = Fold::default();
    fold.push(&input_ev(1));
    fold.push(&input_ev(2));
    assert_eq!(
        fold.turns().count(),
        1,
        "duplicate AgentInput with identical message_id must not create two turns"
    );
}

#[test]
fn pre_turn_and_idle_warnings_become_first_class_timeline_notices() {
    let id = AgentId::new();
    let m1 = MessageId::new();
    let mut fold = Fold::default();
    // Startup warnings emitted by antigravity-native / cursor-native BEFORE Turn 1.
    fold.push(&ev(
        1,
        EventKind::AgentWarning {
            id,
            message: "Antigravity CLI（agy）不支持按单次会话临时挂载 MCP".into(),
        },
    ));
    fold.push(&ev(
        2,
        EventKind::AgentWarning {
            id,
            message: "headless permissions notice".into(),
        },
    ));
    fold.push(&ev(
        3,
        EventKind::AgentInput {
            id,
            message_id: m1,
            text: "hello".into(),
            from: Some(MessageSource::Human),
            reply_to: None,
            thread: None,
            reply_excerpt: None,
            attachments: Vec::new(),
            notices: Vec::new(),
            queued: false,
            queued_reason: None,
        },
    ));
    fold.push(&ev(4, EventKind::AgentTurnStarted { id, message_id: m1 }));
    fold.push(&ev(
        5,
        EventKind::AgentWarning {
            id,
            message: "in-turn retry".into(),
        },
    ));
    fold.push(&ev(
        6,
        EventKind::AgentTurnCompleted {
            id,
            message_id: m1,
            stop_reason: StopReason::EndTurn,
        },
    ));
    // Idle warning after Turn 1 completes must NOT be stuffed into Turn 1.
    fold.push(&ev(
        7,
        EventKind::AgentWarning {
            id,
            message: "cannot resume previous session; started a new one".into(),
        },
    ));
    fold.push(&ev(8, EventKind::AgentCompacted { id }));
    fold.push(&ev(
        9,
        EventKind::AgentAdopted {
            id,
            message_id: None,
        },
    ));

    assert_eq!(fold.entries.len(), 6);
    assert!(matches!(
        &fold.entries[0],
        TimelineEntry::Notice {
            seq: 1,
            level: TimelineNoticeLevel::Warning,
            message,
            ..
        } if message.contains("Antigravity CLI")
    ));
    assert!(matches!(
        &fold.entries[1],
        TimelineEntry::Notice {
            seq: 2,
            level: TimelineNoticeLevel::Warning,
            ..
        }
    ));
    let turn = fold.entries[2].as_turn().expect("Turn 1 at index 2");
    assert_eq!(turn.items.len(), 1);
    assert!(matches!(
        &turn.items[0],
        TranscriptItem::Warning { message } if message == "in-turn retry"
    ));
    assert!(matches!(
        &fold.entries[3],
        TimelineEntry::Notice {
            seq: 7,
            level: TimelineNoticeLevel::Warning,
            message,
            ..
        } if message.contains("cannot resume")
    ));
    assert!(matches!(
        &fold.entries[4],
        TimelineEntry::Notice {
            seq: 8,
            level: TimelineNoticeLevel::Info,
            ..
        }
    ));
    assert!(matches!(
        &fold.entries[5],
        TimelineEntry::Notice {
            seq: 9,
            level: TimelineNoticeLevel::Info,
            ..
        }
    ));
}

#[test]
fn folds_lead_rounds_handoffs_and_segments_in_exact_seq_order() {
    use crossagents_core::{
        ClaimRole, Handoff, HandoffId, HandoffKind, Run, RunConfig, RunId, RunMode, RunStatus,
        TaskId, TaskStatus, WorkId,
    };
    let (lead, worker, reviewer, bystander) = (
        AgentId::new(),
        AgentId::new(),
        AgentId::new(),
        AgentId::new(),
    );
    let (w1, r1, r2, t1) = (WorkId::new(), RunId::new(), RunId::new(), TaskId::new());
    let now = Utc::now();
    let sample_run = |id: RunId, title: &str| Run {
        origin_chat_id: None,
        work_id: Some(w1),
        continuation: None,
        id,
        title: title.into(),
        request: "ship it".into(),
        planner: lead,
        status: RunStatus::Running,
        config: RunConfig {
            worker,
            reviewer: Some(reviewer),
            auto_approve: true,
            max_attempts: 3,
            team: vec![worker, reviewer],
            policy: Default::default(),
        },
        repo: std::path::PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: "crossagents/run".into(),
        mode: RunMode::worktree(),
        note: None,
        plan: Vec::new(),
        lead_note: None,
        landed: None,
        summary: None,
        checks: Vec::new(),
        checks_state: None,
        checks_snapshot: None,
        checks_commit: None,
        nothing_to_land: false,
        created_at: now,
        updated_at: now,
    };
    let handoff = |from: Option<AgentId>, to: AgentId| Handoff {
        id: HandoffId::new(),
        run_id: r1,
        task_id: t1,
        task_key: "a".into(),
        kind: HandoffKind::Assign,
        from,
        from_name: Some("lead".into()),
        to,
        to_name: "worker".into(),
        template: None,
        reason: None,
        goal: "implement a".into(),
        files: vec!["src/lib.rs".into()],
        summary: None,
        decisions: Vec::new(),
        open_questions: Vec::new(),
        context_tokens: None,
        fresh: false,
        outcome: None,
        at: now,
    };
    let events = vec![
        ev(1, EventKind::RunCreated { run: Box::new(sample_run(r1, "Round 1")) }),
        ev(2, EventKind::RunStatusChanged { id: r1, from: RunStatus::Planning, to: RunStatus::Running, note: None }),
        ev(3, EventKind::TaskHandedOff { run_id: r1, handoff: handoff(Some(lead), worker) }),
        ev(4, EventKind::AgentSegmentStarted { id: worker, run_id: r1, task_id: t1, key: "a".into(), title: "Task A".into(), role: ClaimRole::Worker, session_id: Some("sess-1".into()) }),
        ev(5, EventKind::AgentInput { id: worker, message_id: MessageId::new(), text: "go".into(), queued: false, from: Some(MessageSource::task(r1, t1)), reply_to: None, thread: None, reply_excerpt: None, attachments: Vec::new(), notices: Vec::new(), queued_reason: None }),
        ev(6, EventKind::AgentSegmentEnded { id: worker, run_id: r1, task_id: t1, key: "a".into(), title: "Task A".into(), role: ClaimRole::Worker, status: TaskStatus::Merged, session_id: Some("sess-1".into()) }),
        ev(7, EventKind::TaskHandedOff { run_id: r1, handoff: handoff(Some(worker), reviewer) }),
        ev(8, EventKind::RunStatusChanged { id: r1, from: RunStatus::Running, to: RunStatus::Completed, note: Some("merged".into()) }),
        ev(9, EventKind::RunStatusChanged { id: r1, from: RunStatus::Completed, to: RunStatus::Completed, note: None }),
        ev(10, EventKind::RunCreated { run: Box::new(sample_run(r2, "Round 2")) }),
    ];
    let (mut lead_fold, mut worker_fold, mut rev_fold, mut other_fold) = (
        Fold::for_agent(lead),
        Fold::for_agent(worker),
        Fold::for_agent(reviewer),
        Fold::for_agent(bystander),
    );
    for event in &events {
        lead_fold.push(event);
        worker_fold.push(event);
        rev_fold.push(event);
        other_fold.push(event);
    }
    assert_eq!(lead_fold.entries.iter().map(TimelineEntry::seq).collect::<Vec<_>>(), vec![1, 3, 7, 8, 10]);
    let places = crossagents_core::round_places(&[
        crossagents_core::RoundSeat { run_id: r1, work_id: w1, created_at: now },
        crossagents_core::RoundSeat { run_id: r2, work_id: w1, created_at: now + chrono::Duration::seconds(1) },
    ]);
    apply_round_places(&mut lead_fold.entries, &places);
    assert!(matches!(&lead_fold.entries[0], TimelineEntry::RoundStarted { round: 1, work_id: Some(w), .. } if *w == w1));
    assert!(matches!(&lead_fold.entries[3], TimelineEntry::RoundEnded { round: 1, status: RunStatus::Completed, note: Some(n), .. } if n == "merged"));
    assert!(matches!(&lead_fold.entries[4], TimelineEntry::RoundStarted { round: 2, run_id, .. } if *run_id == r2));
    assert_eq!(worker_fold.entries.iter().map(TimelineEntry::seq).collect::<Vec<_>>(), vec![3, 4, 5, 6, 7]);
    assert!(matches!(&worker_fold.entries[1], TimelineEntry::SegmentStarted { key, role: ClaimRole::Worker, session_id: Some(s), .. } if key == "a" && s == "sess-1"));
    assert!(matches!(&worker_fold.entries[3], TimelineEntry::SegmentEnded { key, status: TaskStatus::Merged, .. } if key == "a"));
    assert_eq!(rev_fold.entries.iter().map(TimelineEntry::seq).collect::<Vec<_>>(), vec![7]);
    assert!(matches!(&rev_fold.entries[0], TimelineEntry::Handoff { seq: 7, .. }));
    assert!(other_fold.entries.is_empty());
    assert_eq!(other_fold.last_seq, 10);
    let (page, total, has_more) = worker_fold.page(Some(2), Some(7), false);
    assert_eq!((total, has_more), (5, true));
    assert_eq!(page.iter().map(TimelineEntry::seq).collect::<Vec<_>>(), vec![5, 6]);
    assert!(worker_fold.approx_bytes() > 0 && lead_fold.approx_bytes() > 0);
}

#[path = "round_tests.rs"]
mod round_tests;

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
            detail: ToolDetail { exit_code: Some(0), ..Default::default() },
        },
    ));
    fold.push(&ev(
        10,
        EventKind::AgentTurnCompleted { id, message_id, stop_reason: StopReason::EndTurn },
    ));
    let (completed, _, _) = fold.page(Some(1), None, true);
    let TranscriptItem::ToolCall { has_detail, detail, .. } = &completed[0].as_turn().unwrap().items[1]
    else {
        panic!("expected exit-only command");
    };
    assert_eq!(*has_detail, Some(true));
    assert!(detail.is_none());
    let (_, detail) = fold.tool_call("exit-only").unwrap();
    assert_eq!(detail.unwrap().exit_code, Some(0));
}
