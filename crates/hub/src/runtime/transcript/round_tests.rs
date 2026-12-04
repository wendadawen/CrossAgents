use super::*;

#[test]
fn a_creation_event_without_a_work_still_takes_the_store_round() {
    use crossagents_core::{RoundSeat, Run, RunConfig, RunId, RunMode, RunStatus, WorkId, round_places};
    let lead = AgentId::new();
    let (w1, r1, r2, gone) = (WorkId::new(), RunId::new(), RunId::new(), RunId::new());
    let t0 = Utc::now();
    let t1 = t0 + chrono::Duration::seconds(1);
    let t2 = t0 + chrono::Duration::seconds(2);
    let sample = |id: RunId, work_id: Option<WorkId>, at| Run {
        origin_chat_id: None,
        work_id,
        continuation: None,
        id,
        title: "round".into(),
        request: "ship it".into(),
        planner: lead,
        status: RunStatus::Running,
        config: RunConfig {
            worker: lead,
            reviewer: None,
            auto_approve: true,
            max_attempts: 3,
            team: Vec::new(),
            policy: Default::default(),
        },
        repo: std::path::PathBuf::from("/repo"),
        base_branch: "main".into(),
        branch: String::new(),
        mode: RunMode::in_place(crossagents_core::WorkspaceVcs::None),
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
        created_at: at,
        updated_at: at,
    };
    let mut fold = Fold::for_agent(lead);
    for event in [
        ev(1, EventKind::RunCreated { run: Box::new(sample(r1, None, t0)) }),
        ev(2, EventKind::RunStatusChanged { id: r1, from: RunStatus::Running, to: RunStatus::Completed, note: None }),
        ev(3, EventKind::RunCreated { run: Box::new(sample(r2, Some(w1), t2)) }),
    ] {
        fold.push(&event);
    }
    assert!(matches!(&fold.entries[0], TimelineEntry::RoundStarted { round: 1, work_id: None, run_id, .. } if *run_id == r1));
    assert!(matches!(&fold.entries[2], TimelineEntry::RoundStarted { round: 1, work_id: Some(w), run_id, .. } if *w == w1 && *run_id == r2));
    let places = round_places(&[
        RoundSeat { run_id: r1, work_id: w1, created_at: t0 },
        RoundSeat { run_id: gone, work_id: w1, created_at: t1 },
        RoundSeat { run_id: r2, work_id: w1, created_at: t2 },
    ]);
    let (mut page, _, _) = fold.page(Some(1), Some(4), false);
    apply_round_places(&mut page, &places);
    assert!(matches!(&page[0], TimelineEntry::RoundStarted { round: 3, work_id: Some(w), run_id, .. } if *w == w1 && *run_id == r2));
    apply_round_places(&mut fold.entries, &places);
    assert!(matches!(&fold.entries[0], TimelineEntry::RoundStarted { round: 1, work_id: Some(w), .. } if *w == w1));
    assert!(matches!(&fold.entries[1], TimelineEntry::RoundEnded { round: 1, work_id: Some(w), .. } if *w == w1));
    assert!(matches!(&fold.entries[2], TimelineEntry::RoundStarted { round: 3, work_id: Some(w), .. } if *w == w1));
}
