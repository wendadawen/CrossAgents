use crossagents_core::{ChecksState, LandMode, Landing, RunStatus, TaskId, TaskStatus};

use super::tests_helpers::Fixture;

#[tokio::test]
async fn round_outcomes_keep_delivery_task_and_check_states_distinct() {
    use RunStatus::{Cancelled, Completed, Failed};
    use TaskStatus::{Cancelled as Dropped, Failed as TaskFailed, Merged, Running};

    let cases = [
        (
            vec![Merged; 8]
                .into_iter()
                .chain([Dropped; 2])
                .collect::<Vec<_>>(),
            true,
            Some(ChecksState::NotConfigured),
            None,
            Completed,
        ),
        (
            vec![Merged, Dropped],
            false,
            Some(ChecksState::NotApplicable { declared: 2 }),
            None,
            Completed,
        ),
        (vec![Merged, Dropped], false, None, None, Completed),
        (vec![Merged, Running], false, None, None, Completed),
        (
            vec![Merged, Dropped],
            false,
            Some(ChecksState::Ran),
            Some(true),
            Completed,
        ),
        (
            vec![Dropped],
            true,
            Some(ChecksState::NotConfigured),
            None,
            Completed,
        ),
        (vec![Dropped], false, None, None, Cancelled),
        (
            vec![Merged, TaskFailed],
            true,
            Some(ChecksState::NotConfigured),
            None,
            Failed,
        ),
        (
            vec![Merged, TaskFailed, Dropped],
            true,
            Some(ChecksState::Ran),
            Some(true),
            Failed,
        ),
        (vec![TaskFailed], false, None, None, Failed),
        (
            vec![Merged],
            true,
            Some(ChecksState::Ran),
            Some(false),
            Failed,
        ),
        (
            vec![Merged, Dropped],
            false,
            Some(ChecksState::Ran),
            Some(false),
            Failed,
        ),
    ];

    for (statuses, landed, checks_state, passed, expected) in cases {
        let f = Fixture::new(&[]).await;
        let mut run = f.run().await;
        if landed {
            run.landed = Some(Landing {
                mode: LandMode::Merge,
                by: "person".into(),
                reference: "0123456789abcdef0123456789abcdef01234567".into(),
                at: chrono::Utc::now(),
            });
        }
        run.checks_state = checks_state;
        if passed.is_some() {
            run.checks_commit = Some(if landed { "0123456789abcdef0123456789abcdef01234567" } else { "fake-head" }.into());
            run.checks_expected = Some(vec!["check".into()]);
        }
        run.checks = passed
            .into_iter()
            .map(|passed| {
                crate::verify::test_check("check".into(), if passed { 0 } else { 1 }, String::new())
            })
            .collect();
        f.store.update_run(&run).await.unwrap();

        for (index, status) in statuses.iter().copied().enumerate() {
            let mut task = f.task.clone();
            task.status = status;
            if index == 0 {
                f.store.update_task(&task).await.unwrap();
            } else {
                task.id = TaskId::new();
                task.key = format!("task-{index}");
                f.store.insert_task(&task).await.unwrap();
            }
        }

        let context =
            format!("{statuses:?}, landed={landed}, checks={checks_state:?}, passed={passed:?}");
        let closed = f
            .orchestrator
            .finish(run.id, Some("done".into()), true)
            .await
            .unwrap();
        assert_eq!(closed.status, expected, "{context}");
        let stored = f.run().await;
        assert_eq!(stored.status, expected, "{context}");
        assert_eq!(stored.checks_state, checks_state, "{context}");
        assert_eq!(stored.checks, run.checks, "{context}");
        assert_eq!(stored.landed, run.landed, "{context}");
        if landed {
            assert!(!stored.nothing_to_land, "{context}");
        }
        let history = f.store.list_run_history(None).await.unwrap();
        assert_eq!(history.len(), 1, "{context}");
        assert_eq!(history[0].status, expected, "{context}");
        assert_eq!(history[0].landed, run.landed, "{context}");
        assert_eq!(
            history[0]
                .tasks
                .iter()
                .filter(|t| t.status == Merged)
                .count(),
            statuses.iter().filter(|s| **s == Merged).count(),
            "{context}"
        );
        assert_eq!(
            history[0]
                .tasks
                .iter()
                .filter(|t| t.status == TaskFailed)
                .count(),
            statuses.iter().filter(|s| **s == TaskFailed).count(),
            "{context}"
        );
        assert_eq!(
            history[0]
                .tasks
                .iter()
                .filter(|t| t.status == Dropped)
                .count(),
            statuses
                .iter()
                .filter(|s| matches!(s, Dropped | Running))
                .count(),
            "{context}"
        );
        let notices = f.store.list_human_items(false).await.unwrap();
        let note = notices
            .iter()
            .find(|n| n.run_id == Some(run.id) && n.text.starts_with("done"))
            .unwrap();
        if checks_state.is_some() && passed.is_none() {
            assert!(note.text.contains("未执行验证"), "{context}: {}", note.text);
            assert!(!note.text.contains("通过"), "{context}: {}", note.text);
        }
        if statuses.contains(&TaskFailed) {
            assert!(note.text.contains("失败"), "{context}: {}", note.text);
        }
        if statuses.contains(&Dropped) || statuses.contains(&Running) {
            assert!(note.text.contains("取消"), "{context}: {}", note.text);
        }
    }
}

#[tokio::test]
async fn explicit_wait_survives_idle_and_clock_ticks_until_resumed() {
    use crossagents_core::{ContinuationPolicy, ContinuationState};
    use serde_json::json;

    let f = Fixture::new(&[]).await;
    let mut run = f.run().await;
    run.config.policy.continuation = Some(ContinuationPolicy {
        max_attempts: 3,
        interval_seconds: 1,
    });
    let mut state = ContinuationState::new(run.planner);
    state.phase = "finalize".into();
    state.attempts = 2;
    state.next_at = Some(chrono::Utc::now() - chrono::Duration::seconds(60));
    run.continuation = Some(Box::new(state));
    f.store.update_run(&run).await.unwrap();
    let wait = json!({ "reason": "Keep this round open for discussion" });
    // A wait is no substitute for settling open tasks, nor may a worker park the lead's run.
    assert!(f.orchestrator.call_tool(&f.lead, "run_wait", wait.clone()).await.is_err());
    assert!(f.orchestrator.call_tool(&f.worker, "run_wait", wait.clone()).await.is_err());
    let mut task = f.task().await;
    task.status = TaskStatus::Merged;
    f.store.update_task(&task).await.unwrap();
    run.status = RunStatus::AwaitingApproval;
    f.store.update_run(&run).await.unwrap();
    assert!(f.orchestrator.call_tool(&f.lead, "run_wait", wait.clone()).await.is_err());
    run.status = RunStatus::Running;
    f.store.update_run(&run).await.unwrap();

    f.orchestrator.call_tool(&f.lead, "run_wait", wait.clone()).await.unwrap();
    let parked = f.run().await;
    assert_eq!(parked.status, RunStatus::Running);
    let state = parked.continuation.as_ref().unwrap();
    assert_eq!(state.phase, "waiting_user");
    assert_eq!(state.next_step, "Keep this round open for discussion");
    assert_eq!(state.next_at, None);
    assert_eq!(state.attempts, 2);
    f.orchestrator.call_tool(&f.lead, "run_wait", wait).await.unwrap();
    // A discussion answer can run another ordinary turn without losing the wait.
    f.host.busy.store(true, std::sync::atomic::Ordering::SeqCst);
    f.orchestrator.continue_runs().await;
    f.host.busy.store(false, std::sync::atomic::Ordering::SeqCst);
    f.orchestrator.settle_continuation(f.lead.id).await;
    f.orchestrator.continue_runs().await;
    assert_eq!(f.run().await, parked);
    assert!(f.host.notices.lock().await.is_empty());
    let error = f.orchestrator.call_tool(&f.lead, "task_create", json!({ "tasks": [] })).await.unwrap_err();
    assert!(error.to_string().contains("run_resume"));

    f.orchestrator.call_tool(&f.lead, "run_resume", json!({})).await.unwrap();
    let resumed = f.run().await;
    assert_eq!(resumed.continuation.as_ref().unwrap().phase, "finalize");
    assert_eq!(resumed.continuation.as_ref().unwrap().attempts, 0);
    assert!(resumed.continuation.as_ref().unwrap().next_at.is_some());
    f.orchestrator.call_tool(&f.lead, "run_resume", json!({})).await.unwrap();
    assert_eq!(f.run().await, resumed);

    // A tripped breaker remains a separate human decision even after a discussion.
    let mut run = resumed;
    let state = run.continuation.as_deref_mut().unwrap();
    state.health.pause(chrono::Utc::now(), "repeated delivery failure".into());
    f.store.update_run(&run).await.unwrap();
    f.orchestrator.call_tool(&f.lead, "run_wait", json!({ "reason": "Discuss failures" })).await.unwrap();
    f.orchestrator.call_tool(&f.lead, "run_resume", json!({})).await.unwrap();
    let state = f.run().await.continuation.unwrap();
    assert_eq!(state.phase, "automation_paused");
    assert!(state.health.is_paused());
    assert_eq!(state.next_at, None);
}

#[tokio::test]
async fn an_open_pr_receipt_is_not_a_local_merge_or_a_current_verified_version() {
    use crossagents_core::{RunDeliveryState, RunVerification};
    let f = Fixture::new(&[]).await;
    let mut run = f.run().await;
    run.landed = Some(Landing {
        mode: LandMode::Pr,
        reference: "https://example.test/pull/1".into(),
        by: "person".into(),
        at: chrono::Utc::now(),
    });
    run.checks_state = Some(ChecksState::Ran);
    run.checks_commit = Some("old-sha".into());
    run.checks_expected = Some(vec!["check".into()]);
    run.checks = vec![crate::verify::test_check("check".into(), 0, String::new())];
    let mut task = f.task().await;
    task.status = TaskStatus::Merged;
    f.store.update_task(&task).await.unwrap();
    f.store.update_run(&run).await.unwrap();
    let finished = f.orchestrator.finish(run.id, None, false).await.unwrap();
    let delivery = finished.delivery.as_ref().unwrap();
    assert_eq!(delivery.state, RunDeliveryState::PrOpened);
    assert_eq!(delivery.reference.as_deref(), Some("https://example.test/pull/1"));
    assert_eq!(delivery.verification, RunVerification::Unverified);
    assert!(!finished.merged_into_base());
    assert!(!finished.awaits_landing());
    assert!(finished.pending_since.is_none());
    let notes = f.store.list_human_items(true).await.unwrap();
    assert!(notes.iter().any(|item| item.text.contains("已创建 PR")));
    assert!(!notes.iter().any(|item| item.text.contains("已合并到")));
}
