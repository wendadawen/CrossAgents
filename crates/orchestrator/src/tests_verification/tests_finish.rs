use crossagents_core::{
    CheckResult, ChecksState, LandMode, Landing, RunStatus, TaskId, TaskStatus,
};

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
                reference: "landed-sha".into(),
                at: chrono::Utc::now(),
            });
        }
        run.checks_state = checks_state;
        run.checks = passed
            .into_iter()
            .map(|passed| CheckResult {
                command: "check".into(),
                exit_code: Some(if passed { 0 } else { 1 }),
                passed,
                output: String::new(),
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
