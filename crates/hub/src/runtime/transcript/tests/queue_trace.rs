use super::*;

/// The GUI reducer consumes the same persisted event trace and contract assertions.
#[test]
fn queue_timeline_trace_has_identical_incremental_and_replayed_anchors() {
    let trace: serde_json::Value =
        serde_json::from_str(include_str!("queue_trace.json")).unwrap();
    let agent: AgentId = serde_json::from_value(trace["agent_id"].clone()).unwrap();
    let events: Vec<Event> = serde_json::from_value(trace["events"].clone()).unwrap();
    let mut live = Fold::for_agent(agent);
    for (index, event) in events.iter().enumerate() {
        live.push(event);
        let mut replay = Fold::for_agent(agent);
        for event in &events[..=index] {
            replay.push(event);
        }
        assert_eq!(live.entries, replay.entries);
        assert_eq!(live.messages, replay.messages);
        assert_eq!(live.early_steer_reads(), replay.early_steer_reads());
        if event.seq == 13 {
            assert_eq!(live.early_steer_reads().len(), 1);
        }
        if event.seq == 14 {
            assert!(live.early_steer_reads().is_empty());
        }
        if let EventKind::AgentDeliveryChanged {
            delivery, pending: Some(pending), ..
        } = &event.kind {
            assert_eq!(delivery.queued, pending.len());
            assert_eq!(serde_json::to_value(pending).unwrap(), trace["queue_at_seq"][event.seq.to_string()]);
            let (page, _, _) = live.page(Some(1), None, false);
            let active = live.active_outside_page(&page);
            let messages = live.page_messages(&page, pending, active.as_ref());
            assert!(pending.iter().all(|id| messages.iter().any(|m| m.message_id == *id)));
        }
    }
    let seqs: Vec<_> = live.entries.iter().map(TimelineEntry::seq).collect();
    assert_eq!(serde_json::to_value(seqs).unwrap(), trace["entry_seqs"]);
    let executions: Vec<_> = live.turns().map(|turn| turn.seq).collect();
    assert_eq!(serde_json::to_value(executions).unwrap(), trace["execution_seqs"]);
    let turns: Vec<_> = live.turns().collect();
    assert!(matches!(&turns[0].items[..], [TranscriptItem::Steer {
        parent_message_id: Some(parent), read_at: Some(read), accepted_at, ..
    }] if *parent == turns[0].message_id && *read == events[12].ts && *accepted_at == events[13].ts));
    assert!(matches!(&turns[1].items[..], [TranscriptItem::Steer {
        parent_message_id: None, read_at: None, ..
    }]));
    assert_eq!(turns[1].stop_reason, Some(StopReason::EndTurn));
    assert!(matches!(live.entries[6], TimelineEntry::InputRefused {
        reason: QueuedReason::OutcomeUnknown, ..
    }));
    let (page, _, _) = live.page(Some(1), None, false);
    let canonical = live.page_messages(&page, &[], None);
    assert_eq!(canonical[0].accepted_seq, 3);
    assert_eq!(canonical[0].execution_seq, Some(18));
}
