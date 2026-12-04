use super::*;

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
        checks_expected: None,
        delivery: None,
        pending_since: None,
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
        ev(
            1,
            EventKind::RunCreated {
                run: Box::new(sample_run(r1, "Round 1")),
            },
        ),
        ev(
            2,
            EventKind::RunStatusChanged {
                id: r1,
                from: RunStatus::Planning,
                to: RunStatus::Running,
                note: None,
            },
        ),
        ev(
            3,
            EventKind::TaskHandedOff {
                run_id: r1,
                handoff: handoff(Some(lead), worker),
            },
        ),
        ev(
            4,
            EventKind::AgentSegmentStarted {
                id: worker,
                run_id: r1,
                task_id: t1,
                key: "a".into(),
                title: "Task A".into(),
                role: ClaimRole::Worker,
                session_id: Some("sess-1".into()),
            },
        ),
        ev(
            5,
            EventKind::AgentInput {
                id: worker,
                message_id: MessageId::new(),
                text: "go".into(),
                queued: false,
                from: Some(MessageSource::task(r1, t1)),
                reply_to: None,
                thread: None,
                reply_excerpt: None,
                attachments: Vec::new(),
                notices: Vec::new(),
                queued_reason: None,
            },
        ),
        ev(
            6,
            EventKind::AgentSegmentEnded {
                id: worker,
                run_id: r1,
                task_id: t1,
                key: "a".into(),
                title: "Task A".into(),
                role: ClaimRole::Worker,
                status: TaskStatus::Merged,
                session_id: Some("sess-1".into()),
            },
        ),
        ev(
            7,
            EventKind::TaskHandedOff {
                run_id: r1,
                handoff: handoff(Some(worker), reviewer),
            },
        ),
        ev(
            8,
            EventKind::RunStatusChanged {
                id: r1,
                from: RunStatus::Running,
                to: RunStatus::Completed,
                note: Some("merged".into()),
            },
        ),
        ev(
            9,
            EventKind::RunStatusChanged {
                id: r1,
                from: RunStatus::Completed,
                to: RunStatus::Completed,
                note: None,
            },
        ),
        ev(
            10,
            EventKind::RunCreated {
                run: Box::new(sample_run(r2, "Round 2")),
            },
        ),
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
    assert_eq!(
        lead_fold
            .entries
            .iter()
            .map(TimelineEntry::seq)
            .collect::<Vec<_>>(),
        vec![1, 3, 7, 8, 10]
    );
    let places = crossagents_core::round_places(&[
        crossagents_core::RoundSeat {
            run_id: r1,
            work_id: w1,
            created_at: now,
        },
        crossagents_core::RoundSeat {
            run_id: r2,
            work_id: w1,
            created_at: now + chrono::Duration::seconds(1),
        },
    ]);
    apply_round_places(&mut lead_fold.entries, &places);
    assert!(
        matches!(&lead_fold.entries[0], TimelineEntry::RoundStarted { round: 1, work_id: Some(w), .. } if *w == w1)
    );
    assert!(
        matches!(&lead_fold.entries[3], TimelineEntry::RoundEnded { round: 1, status: RunStatus::Completed, note: Some(n), .. } if n == "merged")
    );
    assert!(
        matches!(&lead_fold.entries[4], TimelineEntry::RoundStarted { round: 2, run_id, .. } if *run_id == r2)
    );
    assert_eq!(
        worker_fold
            .entries
            .iter()
            .map(TimelineEntry::seq)
            .collect::<Vec<_>>(),
        vec![3, 4, 5, 6, 7]
    );
    assert!(
        matches!(&worker_fold.entries[1], TimelineEntry::SegmentStarted { key, role: ClaimRole::Worker, session_id: Some(s), .. } if key == "a" && s == "sess-1")
    );
    assert!(
        matches!(&worker_fold.entries[3], TimelineEntry::SegmentEnded { key, status: TaskStatus::Merged, .. } if key == "a")
    );
    assert_eq!(
        rev_fold
            .entries
            .iter()
            .map(TimelineEntry::seq)
            .collect::<Vec<_>>(),
        vec![7]
    );
    assert!(matches!(
        &rev_fold.entries[0],
        TimelineEntry::Handoff { seq: 7, .. }
    ));
    assert!(other_fold.entries.is_empty());
    assert_eq!(other_fold.last_seq, 10);
    let (page, total, has_more) = worker_fold.page(Some(2), Some(7), false);
    assert_eq!((total, has_more), (5, true));
    assert_eq!(
        page.iter().map(TimelineEntry::seq).collect::<Vec<_>>(),
        vec![5, 6]
    );
    assert!(worker_fold.approx_bytes() > 0 && lead_fold.approx_bytes() > 0);
}
