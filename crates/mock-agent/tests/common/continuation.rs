//! Durable continuation setup reused by recovery and cancellation cases.
use super::TestHub;
use chrono::Duration;
use crossagents_core::{
    AgentClaim, ClaimRole, ContinuationState, NoticeClass, PendingNotice, Run, RunId, RunRecord,
    WorkspaceVcs,
};
use serde_json::json;

pub async fn fixture(t: &TestHub) -> (Run, PendingNotice) {
    let lead = t.add_team_agent("Vale", None).await;
    let mate = t.add_team_agent("Fern", None).await;
    let work =
        super::work::insert_group(t, "Discussion", lead.cwd.clone(), lead.id, vec![mate.id]).await;
    let now = work.created_at;
    let store = t.hub.bus.store();
    let mut run: Run = serde_json::from_value(json!({
        "id": RunId::new(), "work_id": work.id, "title": "Discussion",
        "request": "Keep this round open", "planner": lead.id, "status": "planning",
        "config": {"worker": mate.id, "max_attempts": 3, "team": [mate.id],
            "policy": {"continuation": {"max_attempts": 3, "interval_seconds": 3600}}},
        "repo": lead.cwd, "base_branch": "", "branch": "",
        "mode": crossagents_core::RunMode::in_place(WorkspaceVcs::None),
        "created_at": now, "updated_at": now
    }))
    .unwrap();
    let mut state = ContinuationState::new(lead.id);
    state.attempts = 1;
    state.last_attempt_at = Some(now);
    state.next_at = Some(now + Duration::hours(1));
    state.phase = "continue".into();
    state.health.runs.push(RunRecord { at: now, ok: false });
    run.continuation = Some(Box::new(state));
    store.insert_run(&run).await.unwrap();
    store
        .claim_agent(&AgentClaim::new(
            lead.id,
            run.id,
            None,
            ClaimRole::Lead,
            false,
        ))
        .await
        .unwrap();
    let notice = PendingNotice {
        agent: lead.id,
        topic: format!("continuation:{}", run.id),
        line: "OLD AUTOMATIC CONTINUATION".into(),
        class: NoticeClass::Decide,
        first_at: now,
        updated_at: now,
        carried_by: None,
        wake_tries: 0,
    };
    (run, notice)
}

pub async fn tool(t: &TestHub, run: &Run, name: &str, args: serde_json::Value) {
    let token = t.hub.issue_agent_token(run.planner).await;
    t.client
        .post(format!("{}/v1/me/tools/{name}", t.base))
        .bearer_auth(token)
        .json(&args)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
}

/// Waits for the actual persisted notice carrier and returns its physical message identity.
pub async fn wait_carrier(
    w: &mut super::Watcher,
    agent: crossagents_core::AgentId,
    topic: &str,
    what: &str,
) -> crossagents_core::MessageId {
    let receipt = w
        .until(what, |event| {
            matches!(&event.kind,
                crossagents_core::EventKind::NoticeCarried { id, notices, .. }
                if *id == agent && notices.iter().any(|notice| notice.topic == topic)
            )
        })
        .await;
    let crossagents_core::EventKind::NoticeCarried { message_id, .. } = receipt.kind else {
        unreachable!()
    };
    message_id
}
